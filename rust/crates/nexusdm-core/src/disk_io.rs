//! Cross-platform positioned disk I/O without `unsafe`.
//!
//! - POSIX: `std::os::unix::fs::FileExt::write_at` (`pwrite`).
//! - Windows: `std::os::windows::fs::FileExt::seek_write`.
//! - The temporary file `*.udmpart` always lives in the destination folder so
//!   the final rename is atomic and O(1) (never a cross-filesystem copy).
//! - Blocking writes run on dedicated writer threads fed by async channels, so
//!   the tokio runtime is never blocked.
//! - Auto-tuning decides buffer grouping: HDD sorts batches by offset and
//!   flushes in bounded sequential groups; SSD/NVMe use fast parallel lane
//!   flushes. The global queue is bounded by the RAM-derived budget.
//! - Streaming BLAKE3 hashing and optional SHA-256 verification.

use crate::auto_tune::{TuningConfig, MIB};
use bytes::Bytes;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use tokio::sync::{mpsc, oneshot};

/// Maximum size of a grouped sequential flush on rotational disks.
const HDD_FLUSH_GROUP_MAX: usize = 2 * MIB as usize;
/// Maximum writer threads used for one download.
const MAX_WRITER_THREADS: usize = 8;

#[derive(Debug)]
pub enum DiskIoError {
    Io(io::Error),
    NotEnoughSpace { needed: u64, available: u64 },
}

impl fmt::Display for DiskIoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DiskIoError::Io(err) => write!(f, "error de disco: {err}"),
            DiskIoError::NotEnoughSpace { needed, available } => write!(
                f,
                "espacio insuficiente: se necesitan {needed} bytes y hay {available} disponibles"
            ),
        }
    }
}

impl std::error::Error for DiskIoError {}

impl From<io::Error> for DiskIoError {
    fn from(value: io::Error) -> Self {
        DiskIoError::Io(value)
    }
}

/// Returns the `.udmpart` path in the same folder as `final_path`.
pub fn part_path_for(final_path: &Path) -> PathBuf {
    let mut name = final_path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".udmpart");
    final_path.with_file_name(name)
}

/// Returns a destination path that does not overwrite an existing file:
/// `name.ext`, `name (1).ext`, `name (2).ext`, ...
pub fn unique_dest_path(dir: &Path, filename: &str) -> PathBuf {
    // Atomically reserve the chosen name with O_EXCL (create_new) so two
    // concurrent callers cannot pick the same path. The empty placeholder is
    // left in place and truncated/overwritten by the eventual download.
    let reserve = |path: &Path| -> bool {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .is_ok()
    };
    let candidate = dir.join(filename);
    if reserve(&candidate) {
        return candidate;
    }
    let (stem, ext) = match filename.rfind('.') {
        Some(idx) if idx > 0 => (&filename[..idx], &filename[idx..]),
        _ => (filename, ""),
    };
    for counter in 1..10_000u32 {
        let candidate = dir.join(format!("{stem} ({counter}){ext}"));
        if reserve(&candidate) {
            return candidate;
        }
    }
    dir.join(format!("{stem}-{}{ext}", std::process::id()))
}

#[cfg(unix)]
fn write_at_once(file: &File, offset: u64, data: &[u8]) -> io::Result<usize> {
    use std::os::unix::fs::FileExt;
    file.write_at(data, offset)
}

#[cfg(windows)]
fn write_at_once(file: &File, offset: u64, data: &[u8]) -> io::Result<usize> {
    use std::os::windows::fs::FileExt;
    file.seek_write(data, offset)
}

#[cfg(not(any(unix, windows)))]
fn write_at_once(file: &File, offset: u64, data: &[u8]) -> io::Result<usize> {
    use std::io::{Seek, SeekFrom, Write};
    let mut clone = file.try_clone()?;
    clone.seek(SeekFrom::Start(offset))?;
    clone.write(data)
}

/// Positioned write at `offset` without moving the shared file cursor.
/// Retries partial writes until all bytes are stored.
pub fn write_all_at(file: &File, mut offset: u64, mut data: &[u8]) -> io::Result<()> {
    while !data.is_empty() {
        let written = write_at_once(file, offset, data)?;
        if written == 0 {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "no se pudo escribir en el archivo",
            ));
        }
        offset += written as u64;
        data = &data[written..];
    }
    Ok(())
}

/// Free bytes available on the filesystem that holds `dir`.
pub fn available_space(dir: &Path) -> io::Result<u64> {
    fs2::available_space(dir)
}

/// Checks that `dir` has at least `needed` free bytes before downloading.
pub fn ensure_free_space(dir: &Path, needed: u64) -> Result<(), DiskIoError> {
    if needed == 0 {
        return Ok(());
    }
    let available = available_space(dir)?;
    if available < needed {
        return Err(DiskIoError::NotEnoughSpace { needed, available });
    }
    Ok(())
}

struct WriteCmd {
    offset: u64,
    data: Bytes,
    ack: oneshot::Sender<io::Result<()>>,
}

/// Dedicated blocking writer pool for one part file.
pub struct DiskWriter {
    lanes: Vec<mpsc::Sender<WriteCmd>>,
    handles: Vec<thread::JoinHandle<()>>,
    next: AtomicU64,
    file: Arc<File>,
}

impl DiskWriter {
    /// Opens (or creates) the part file in the destination folder.
    ///
    /// `preallocate_bytes` is applied with `set_len` when tuning allows it.
    pub fn open(
        part_path: &Path,
        tuning: &TuningConfig,
        truncate: bool,
        preallocate_bytes: Option<u64>,
    ) -> io::Result<Self> {
        if let Some(parent) = part_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let file = Arc::new(
            OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(truncate)
                .open(part_path)?,
        );
        if truncate {
            if let Some(total) = preallocate_bytes {
                if tuning.preallocate {
                    file.set_len(total)?;
                }
            }
        }

        let writer_count = tuning.writer_threads.clamp(1, MAX_WRITER_THREADS);
        let target_batch = if tuning.sequential_flush {
            (tuning.flush_batch_bytes as usize).clamp(128 * 1024, HDD_FLUSH_GROUP_MAX)
        } else {
            (tuning.flush_batch_bytes as usize).clamp(128 * 1024, 64 * MIB as usize)
        };
        let queue_cap = ((tuning.buffer_bytes / (256 * 1024)).clamp(8, 256)) as usize;

        let mut lanes = Vec::with_capacity(writer_count);
        let mut handles = Vec::with_capacity(writer_count);
        for index in 0..writer_count {
            let (tx, rx) = mpsc::channel::<WriteCmd>(queue_cap);
            let file = Arc::clone(&file);
            let sequential = tuning.sequential_flush;
            let handle = thread::Builder::new()
                .name(format!("nexusdm-disk-{index}"))
                .spawn(move || writer_thread(rx, file, sequential, target_batch))?;
            lanes.push(tx);
            handles.push(handle);
        }

        Ok(Self {
            lanes,
            handles,
            next: AtomicU64::new(0),
            file,
        })
    }

    /// Queues a positioned write and resolves when it has been stored.
    pub async fn write(&self, offset: u64, data: Bytes) -> io::Result<()> {
        let (ack_tx, ack_rx) = oneshot::channel();
        let lane = (self.next.fetch_add(1, Ordering::Relaxed) as usize) % self.lanes.len();
        self.lanes[lane]
            .send(WriteCmd {
                offset,
                data,
                ack: ack_tx,
            })
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "escritor de disco detenido"))?;
        ack_rx
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "escritor de disco detenido"))?
    }

    /// Waits until every previously queued write on every lane has finished.
    pub async fn barrier(&self) -> io::Result<()> {
        let mut waits = Vec::with_capacity(self.lanes.len());
        for lane in &self.lanes {
            let (ack_tx, ack_rx) = oneshot::channel();
            lane.send(WriteCmd {
                offset: 0,
                data: Bytes::new(),
                ack: ack_tx,
            })
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "escritor de disco detenido"))?;
            waits.push(ack_rx);
        }
        for rx in waits {
            rx.await.map_err(|_| {
                io::Error::new(io::ErrorKind::BrokenPipe, "escritor de disco detenido")
            })??;
        }
        Ok(())
    }

    /// Flushes to stable storage (`fsync`) after all queued writes finish.
    pub async fn sync(&self) -> io::Result<()> {
        self.barrier().await?;
        let file = Arc::clone(&self.file);
        tokio::task::spawn_blocking(move || file.sync_all())
            .await
            .map_err(|err| io::Error::other(err.to_string()))?
    }

    /// Stops the writer threads and joins them.
    pub async fn shutdown(mut self) -> io::Result<()> {
        let pending = self.barrier().await;
        self.lanes.clear();
        let handles = std::mem::take(&mut self.handles);
        let joined = tokio::task::spawn_blocking(move || {
            let mut result = Ok(());
            for handle in handles {
                if handle.join().is_err() && result.is_ok() {
                    result = Err(io::Error::other("hilo de disco terminó con pánico"));
                }
            }
            result
        })
        .await
        .map_err(|err| io::Error::other(err.to_string()))?;
        pending?;
        joined
    }
}

fn writer_thread(
    mut rx: mpsc::Receiver<WriteCmd>,
    file: Arc<File>,
    sequential: bool,
    target_batch: usize,
) {
    let mut batch: Vec<WriteCmd> = Vec::new();
    while let Some(first) = rx.blocking_recv() {
        batch.push(first);
        let mut bytes = batch[0].data.len();
        // Group queued writes without blocking up to the target batch size.
        while bytes < target_batch {
            match rx.try_recv() {
                Ok(cmd) => {
                    bytes += cmd.data.len();
                    batch.push(cmd);
                }
                Err(_) => break,
            }
        }
        // Rotational disks: write ascending offsets so the head moves forward.
        if sequential {
            batch.sort_by_key(|cmd| cmd.offset);
        }
        let mut first_error: Option<(io::ErrorKind, String)> = None;
        for cmd in &batch {
            if cmd.data.is_empty() {
                continue;
            }
            if first_error.is_some() {
                continue;
            }
            if let Err(err) = write_all_at(&file, cmd.offset, &cmd.data) {
                first_error = Some((err.kind(), err.to_string()));
            }
            let _ = &file;
        }
        for cmd in batch.drain(..) {
            let result = match &first_error {
                None => Ok(()),
                Some((kind, message)) => Err(io::Error::new(*kind, message.clone())),
            };
            let _ = cmd.ack.send(result);
        }
    }
}

/// Supported checksum algorithms for optional download verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChecksumKind {
    Sha256,
    Blake3,
    /// Legacy 32-hex MD5 support solely for comparing third-party published checksums.
    Md5,
    /// Bare 64-hex digest: matches either SHA-256 or BLAKE3.
    Auto64,
}

impl ChecksumKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ChecksumKind::Sha256 => "sha256",
            ChecksumKind::Blake3 => "blake3",
            ChecksumKind::Md5 => "md5",
            ChecksumKind::Auto64 => "sha256/blake3",
        }
    }
}

/// Parsed user-supplied expected checksum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectedChecksum {
    pub kind: ChecksumKind,
    pub hex: String,
}

/// Parses an expected hash string with optional prefix (`sha256:`, `blake3:`,
/// `md5:`) or auto-detects by hex length (64 = SHA-256/BLAKE3, 32 = MD5 legado).
pub fn parse_expected_checksum(raw: &str) -> Option<ExpectedChecksum> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (explicit, rest) = if let Some((prefix, value)) = trimmed.split_once(':') {
        match prefix.trim().to_ascii_lowercase().as_str() {
            "sha256" | "sha-256" => (Some(ChecksumKind::Sha256), value.trim()),
            "blake3" | "b3" => (Some(ChecksumKind::Blake3), value.trim()),
            "md5" => (Some(ChecksumKind::Md5), value.trim()),
            _ => (None, trimmed),
        }
    } else {
        (None, trimmed)
    };
    let lower = rest.to_ascii_lowercase();
    if !lower.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let kind = match (explicit, lower.len()) {
        (Some(ChecksumKind::Sha256), 64) => ChecksumKind::Sha256,
        (Some(ChecksumKind::Blake3), 64) => ChecksumKind::Blake3,
        (Some(ChecksumKind::Md5), 32) => ChecksumKind::Md5,
        (None, 64) => ChecksumKind::Auto64,
        (None, 32) => ChecksumKind::Md5,
        _ => return None,
    };
    Some(ExpectedChecksum { kind, hex: lower })
}

/// Streaming file hashes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileHashes {
    pub blake3: String,
    pub sha256: Option<String>,
    pub md5: Option<String>,
    pub bytes: u64,
}

impl FileHashes {
    /// Checks `expected` against the computed digests. Returns
    /// `Ok((algorithm_name, matched_hex))` or `Err((algorithm_name, actual_hex))`.
    pub fn verify(
        &self,
        expected: &ExpectedChecksum,
    ) -> Result<(&'static str, String), (&'static str, String)> {
        match expected.kind {
            ChecksumKind::Blake3 => {
                if self.blake3 == expected.hex {
                    Ok(("BLAKE3", self.blake3.clone()))
                } else {
                    Err(("BLAKE3", self.blake3.clone()))
                }
            }
            ChecksumKind::Sha256 => {
                let actual = self.sha256.clone().unwrap_or_default();
                if actual == expected.hex {
                    Ok(("SHA-256", actual))
                } else {
                    Err(("SHA-256", actual))
                }
            }
            ChecksumKind::Md5 => {
                let actual = self.md5.clone().unwrap_or_default();
                if actual == expected.hex {
                    Ok(("MD5", actual))
                } else {
                    Err(("MD5", actual))
                }
            }
            ChecksumKind::Auto64 => {
                if let Some(sha) = &self.sha256 {
                    if *sha == expected.hex {
                        return Ok(("SHA-256", sha.clone()));
                    }
                }
                if self.blake3 == expected.hex {
                    return Ok(("BLAKE3", self.blake3.clone()));
                }
                Err((
                    "SHA-256/BLAKE3",
                    self.sha256.clone().unwrap_or_else(|| self.blake3.clone()),
                ))
            }
        }
    }
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Computes BLAKE3 (streaming) and optionally SHA-256 over a file.
pub fn hash_file(path: &Path, compute_sha256: bool) -> io::Result<FileHashes> {
    hash_file_all(path, compute_sha256, false)
}

/// Computes BLAKE3 (streaming) and optionally SHA-256 and legacy MD5.
pub fn hash_file_all(
    path: &Path,
    compute_sha256: bool,
    compute_md5: bool,
) -> io::Result<FileHashes> {
    use sha2::Digest;

    let mut file = File::open(path)?;
    let mut blake = blake3::Hasher::new();
    let mut sha = compute_sha256.then(sha2::Sha256::new);
    let mut md5 = compute_md5.then(md5::Md5::new);
    let mut buffer = vec![0u8; 1024 * 1024];
    let mut bytes = 0u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        blake.update(&buffer[..read]);
        if let Some(hasher) = sha.as_mut() {
            hasher.update(&buffer[..read]);
        }
        if let Some(hasher) = md5.as_mut() {
            md5::Digest::update(hasher, &buffer[..read]);
        }
        bytes += read as u64;
    }
    let blake3 = blake.finalize().to_hex().to_string();
    let sha256 = sha.map(|hasher| hex_encode(&hasher.finalize()));
    let md5 = md5.map(|hasher| hex_encode(&md5::Digest::finalize(hasher)));
    Ok(FileHashes {
        blake3,
        sha256,
        md5,
        bytes,
    })
}

/// Atomically renames the part file to its final name in the same folder.
pub fn finalize_part(part_path: &Path, final_path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        if final_path.exists() {
            let _ = fs::remove_file(final_path);
        }
    }
    fs::rename(part_path, final_path)?;
    #[cfg(unix)]
    {
        if let Ok(dir) = File::open(final_path.parent().unwrap_or_else(|| Path::new("."))) {
            let _ = dir.sync_all();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auto_tune::{tune, DiskKind, HardwareProfile};

    fn tuning() -> TuningConfig {
        tune(&HardwareProfile {
            total_ram_mb: 8192,
            available_ram_mb: 6000,
            disk_kind: DiskKind::Ssd,
            rotational: false,
            cpu_threads: 4,
        })
    }

    #[test]
    fn part_file_lives_in_same_directory() {
        let part = part_path_for(Path::new("/tmp/downloads/file.zip"));
        assert_eq!(part, PathBuf::from("/tmp/downloads/file.zip.udmpart"));
    }

    #[test]
    fn positioned_writes_cover_whole_file_in_any_order() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("data.bin");
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        write_all_at(&file, 6, b"world!").unwrap();
        write_all_at(&file, 0, b"hello ").unwrap();
        drop(file);
        assert_eq!(fs::read(&path).unwrap(), b"hello world!");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn writer_streams_out_of_order_chunks_and_syncs() {
        let tmp = tempfile::tempdir().unwrap();
        let part = tmp.path().join("file.bin.udmpart");
        let writer = DiskWriter::open(&part, &tuning(), true, Some(10)).unwrap();
        writer.write(5, Bytes::from_static(b"fghij")).await.unwrap();
        writer.write(0, Bytes::from_static(b"abcde")).await.unwrap();
        writer.sync().await.unwrap();
        writer.shutdown().await.unwrap();
        assert_eq!(fs::read(&part).unwrap(), b"abcdefghij");
        assert_eq!(fs::metadata(&part).unwrap().len(), 10);
    }

    #[test]
    fn hashes_match_known_vectors() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("abc.txt");
        fs::write(&path, b"abc").unwrap();
        let hashes = hash_file(&path, true).unwrap();
        assert_eq!(hashes.bytes, 3);
        assert_eq!(
            hashes.blake3,
            "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"
        );
        assert_eq!(
            hashes.sha256.as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
    }

    #[test]
    fn auto_detects_sha256_blake3_and_legacy_md5() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("abc.txt");
        fs::write(&path, b"abc").unwrap();
        let hashes = hash_file_all(&path, true, true).unwrap();
        let sha = parse_expected_checksum(
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        )
        .unwrap();
        assert_eq!(sha.kind, ChecksumKind::Auto64);
        assert!(hashes.verify(&sha).is_ok());
        let b3 = parse_expected_checksum(
            "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85",
        )
        .unwrap();
        assert!(hashes.verify(&b3).is_ok());
        let md5 = parse_expected_checksum("900150983cd24fb0d6963f7d28e17f72").unwrap();
        assert_eq!(md5.kind, ChecksumKind::Md5);
        assert!(hashes.verify(&md5).is_ok());
        let bad = parse_expected_checksum("00000000000000000000000000000000").unwrap();
        assert!(hashes.verify(&bad).is_err());
        assert!(parse_expected_checksum("not-a-hash").is_none());
    }

    #[test]
    fn unique_destination_avoids_overwriting() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("file.zip"), b"a").unwrap();
        assert_eq!(
            unique_dest_path(tmp.path(), "file.zip"),
            tmp.path().join("file (1).zip")
        );
        fs::write(tmp.path().join("file (1).zip"), b"b").unwrap();
        assert_eq!(
            unique_dest_path(tmp.path(), "file.zip"),
            tmp.path().join("file (2).zip")
        );
    }
}

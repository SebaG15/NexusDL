//! Pure Rust SHA-1/SHA-256 backend for librqbit.
//!
//! Upstream `librqbit-sha1-wrapper` 9.1.0 only offers OpenSSL (`crypto-hash`)
//! or `aws-lc-rs` (`sha1-ring`). Nexus Download Manager must build on every OS without OpenSSL,
//! cmake or NASM, so this patched crate keeps the exact upstream API and uses
//! the pure Rust `sha1`/`sha2` crates instead.

use sha1::Digest as _;

pub trait ISha1 {
    fn new() -> Self;
    fn update(&mut self, buf: &[u8]);
    fn finish(self) -> [u8; 20];
}

/// SHA-256 hash trait for BEP 52 (BitTorrent v2) support.
pub trait ISha256 {
    fn new() -> Self;
    fn update(&mut self, buf: &[u8]);
    fn finish(self) -> [u8; 32];

    fn finish_id32(self) -> [u8; 32]
    where
        Self: Sized,
    {
        self.finish()
    }
}

pub struct Sha1Impl {
    inner: sha1::Sha1,
}

impl ISha1 for Sha1Impl {
    fn new() -> Self {
        Self {
            inner: sha1::Sha1::new(),
        }
    }

    fn update(&mut self, buf: &[u8]) {
        self.inner.update(buf);
    }

    fn finish(self) -> [u8; 20] {
        let result = self.inner.finalize();
        let mut out = [0u8; 20];
        out.copy_from_slice(result.as_slice());
        out
    }
}

pub struct Sha256Impl {
    inner: sha2::Sha256,
}

impl ISha256 for Sha256Impl {
    fn new() -> Self {
        Self {
            inner: sha2::Sha256::new(),
        }
    }

    fn update(&mut self, buf: &[u8]) {
        self.inner.update(buf);
    }

    fn finish(self) -> [u8; 32] {
        let result = self.inner.finalize();
        let mut out = [0u8; 32];
        out.copy_from_slice(result.as_slice());
        out
    }
}

pub type Sha1 = Sha1Impl;
pub type Sha256 = Sha256Impl;

#[cfg(test)]
mod tests {
    use super::{ISha1, ISha256, Sha1, Sha256};

    #[test]
    fn sha1_known_vector() {
        let mut h = Sha1::new();
        h.update(b"abc");
        let digest = h.finish();
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "a9993e364706816aba3e25717850c26c9cd0d89d");
    }

    #[test]
    fn sha256_known_vector_empty() {
        let mut h = Sha256::new();
        h.update(b"");
        let got = h.finish();
        let expected: [u8; 32] = [
            0xe3, 0xb0, 0xc4, 0x42, 0x98, 0xfc, 0x1c, 0x14, 0x9a, 0xfb, 0xf4, 0xc8, 0x99, 0x6f,
            0xb9, 0x24, 0x27, 0xae, 0x41, 0xe4, 0x64, 0x9b, 0x93, 0x4c, 0xa4, 0x95, 0x99, 0x1b,
            0x78, 0x52, 0xb8, 0x55,
        ];
        assert_eq!(got, expected);
    }
}

import { DEFAULT_SETTINGS, type AppSettings, type Bootstrap, type ConfirmItem, type SidecarsResponse, type Task } from "./types";

export const KiB = 1024;
export const MiB = 1024 * KiB;
export const GiB = 1024 * MiB;

export function mockBootstrap(): Bootstrap {
  return {
    name: "Nexus Download Manager",
    version: "3.0.0",
    settings: { ...DEFAULT_SETTINGS, default_dir: "/home/user/Descargas" },
    data_dir: "/home/user/.local/share/ndm",
    download_dir: "/home/user/Descargas",
    portable: false,
    disk_free_bytes: 128 * GiB,
    chromium_extension_id: "mfkkeoegfmljkgjdmcfgalogffadmheo",
    firefox_gecko_id: "ndm@ndm.local",
    host_name: "com.ndm.bridge",
    extension_registered: true,
    dark: true,
    effects_active: false,
    low_memory: false,
    platform: "linux",
    version_label: "v3.0.0",
  };
}

function speedWave(center: number, count = 46): number[] {
  const out: number[] = [];
  for (let i = 0; i < count; i += 1) {
    const t = i / (count - 1);
    const wave = 0.72 + 0.22 * Math.sin(t * 9.2) + 0.12 * Math.sin(t * 21.5 + 1.3) + 0.08 * Math.sin(t * 3.1);
    const ramp = Math.min(1, 0.35 + t * 1.3);
    out.push(Math.max(0.08, center * wave * ramp));
  }
  return out;
}

export function mockTasks(): Task[] {
  const ubuntuSize = Math.round(4.5 * GiB);
  const ubuntuDone = Math.round(ubuntuSize * 0.5);
  const ubuntuSegments = Array.from({ length: 8 }, (_, index) => {
    const start = Math.floor((ubuntuSize / 8) * index);
    const end = Math.floor((ubuntuSize / 8) * (index + 1));
    const ratios = [1, 1, 1, 0.86, 0.62, 0.34, 0.12, 0];
    return {
      start,
      end,
      downloaded: Math.round((end - start) * ratios[index]),
      speed_bps: ratios[index] === 1 || ratios[index] === 0 ? 0 : (13.5 * MiB) / 5,
      connections: 1,
    };
  });
  const manualSize = Math.round(22.9 * MiB);
  const backupSize = 500 * MiB;
  const videoSize = Math.round(1.0 * GiB);
  const torrentSize = 629 * MiB;
  return [
    {
      id: "t-ubuntu",
      task_id: "t-ubuntu",
      url: "https://releases.ubuntu.com/24.04/ubuntu-24.04.1-desktop-amd64.iso",
      filename: "ubuntu-24.04.1-desktop-amd64.iso",
      dest_dir: "/home/user/Descargas/Comprimidos",
      category: "comprimido",
      kind_label: "Archivo",
      status: "downloading",
      total_bytes: ubuntuSize,
      downloaded_bytes: ubuntuDone,
      speed_bps: Math.round(13.5 * MiB),
      eta_secs: 169,
      active_connections: 8,
      segments: ubuntuSegments,
    },
    {
      id: "t-backup",
      task_id: "t-backup",
      url: "https://cdn.example.org/backup-proyecto-2026.zip",
      filename: "backup-proyecto-2026.zip",
      dest_dir: "/home/user/Descargas/Comprimidos",
      category: "comprimido",
      kind_label: "Archivo",
      status: "completed",
      total_bytes: backupSize,
      downloaded_bytes: backupSize,
      speed_bps: 0,
      eta_secs: null,
      active_connections: 0,
      segments: [],
    },
    {
      id: "t-video",
      task_id: "t-video",
      url: "https://media.example.net/streams/documental-espacio-4k.mp4",
      filename: "documental-espacio-4k.mp4",
      dest_dir: "/home/user/Descargas/Video",
      category: "video",
      kind_label: "Video",
      status: "paused",
      total_bytes: videoSize,
      downloaded_bytes: Math.round(videoSize * 0.29),
      speed_bps: 0,
      eta_secs: null,
      active_connections: 0,
      segments: [
        { start: 0, end: Math.round(videoSize * 0.5), downloaded: Math.round(videoSize * 0.5) },
        { start: Math.round(videoSize * 0.5), end: videoSize, downloaded: Math.round(videoSize * 0.08) },
      ],
    },
    {
      id: "t-torrent",
      task_id: "t-torrent",
      url: "magnet:?xt=urn:btih:8f3c1c9d2e4b6a7f90ab12cd34ef567890abcdef&dn=debian-12.7.0-amd64-netinst.iso",
      filename: "debian-12.7.0-amd64-netinst.iso.torrent",
      dest_dir: "/home/user/Descargas/Torrents",
      category: "torrent",
      kind_label: "Torrent",
      status: "queued",
      total_bytes: torrentSize,
      downloaded_bytes: 0,
      speed_bps: 0,
      eta_secs: null,
      active_connections: 0,
      segments: [],
    },
    {
      id: "t-manual",
      task_id: "t-manual",
      url: "https://docs.example.com/files/manual-tecnico-v3.pdf",
      filename: "manual-tecnico-v3.pdf",
      dest_dir: "/home/user/Descargas/Documentos",
      category: "documento",
      kind_label: "Archivo",
      status: "downloading",
      total_bytes: manualSize,
      downloaded_bytes: Math.round(manualSize * 0.76),
      speed_bps: Math.round(2.0 * MiB),
      eta_secs: 2,
      active_connections: 3,
      segments: [
        { start: 0, end: Math.round(manualSize / 2), downloaded: Math.round(manualSize / 2) },
        { start: Math.round(manualSize / 2), end: manualSize, downloaded: Math.round(manualSize * 0.26) },
      ],
    },
  ];
}

export function mockProgressTask(): Task {
  const size = Math.round(4.5 * GiB);
  const done = Math.round(size * 0.64);
  const segments = Array.from({ length: 8 }, (_, index) => {
    const start = Math.floor((size / 8) * index);
    const end = Math.floor((size / 8) * (index + 1));
    const ratios = [1, 1, 1, 0.9, 0.62, 0.42, 0.24, 0.05];
    return {
      start,
      end,
      downloaded: Math.round((end - start) * ratios[index]),
      speed_bps: index < 3 ? 0 : index < 6 ? Math.round((8.1 * MiB) / 3) : Math.round((5.4 * MiB) / 2),
      connections: 1,
    };
  });
  return {
    id: "t-ubuntu-progress",
    task_id: "t-ubuntu-progress",
    url: "https://releases.ubuntu.com/24.04/ubuntu-24.04.1-desktop-amd64.iso",
    filename: "ubuntu-24.04.1-desktop-amd64.iso",
    dest_dir: "/home/user/Descargas/Comprimidos",
    category: "comprimido",
    kind_label: "Archivo",
    status: "downloading",
    total_bytes: size,
    downloaded_bytes: done,
    speed_bps: Math.round(13.5 * MiB),
    eta_secs: 124,
    active_connections: 8,
    segments,
  };
}

export const ubuntuSparkline = speedWave(13.5 * MiB);
export const manualSparkline = speedWave(2.0 * MiB, 32);

export function mockConfirm(): ConfirmItem {
  return {
    confirm_id: "confirm-ubuntu-1",
    url: "https://releases.ubuntu.com/24.04/ubuntu-24.04.1-desktop-amd64.iso",
    filename: "ubuntu-24.04.1-desktop-amd64.iso",
    dest_dir: "/home/user/Descargas/Comprimidos",
    category: "comprimido",
  };
}

export function mockSidecars(): SidecarsResponse {
  return {
    user_dir: "/home/user/.local/share/ndm/bin",
    bundled_dir: "/opt/ndm/bin",
    sidecars: [
      { name: "librqbit", available: true, found: true, version: "9.1.0", origin: "bundled" },
      { name: "yt-dlp", available: true, found: true, version: "2026.09.1", origin: "user" },
      { name: "N_m3u8DL-RE", available: false, found: false, version: null, origin: null },
      { name: "ffmpeg", available: true, found: true, version: "7.1", origin: "system" },
      { name: "rclone", available: false, found: false, version: null, origin: null },
      { name: "gallery-dl", available: false, found: false, version: null, origin: null },
      { name: "aria2c", available: false, found: false, version: null, origin: null },
    ],
  };
}

export function defaultSettings(): AppSettings {
  return { ...DEFAULT_SETTINGS, default_dir: "/home/user/Descargas" };
}

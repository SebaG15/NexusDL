import type { Task } from "./types";

const UNITS = ["B", "KiB", "MiB", "GiB", "TiB"];

/** Binary IEC bytes, e.g. `4.5 GiB`. */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < UNITS.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return value >= 100 ? `${value.toFixed(0)} ${UNITS[unit]}` : `${value.toFixed(1)} ${UNITS[unit]}`;
}

export function formatSize(bytes: number): string {
  return bytes > 0 ? formatBytes(bytes) : "--";
}

export function formatSpeed(bps: number): string {
  return bps > 0 ? `${formatBytes(bps)}/s` : "--";
}

export function formatEta(etaSeconds: number | null | undefined): string {
  if (etaSeconds === null || etaSeconds === undefined) return "--";
  const total = Math.max(0, Math.floor(etaSeconds));
  const hours = Math.floor(total / 3600);
  const minutes = Math.floor((total % 3600) / 60);
  const seconds = total % 60;
  if (hours > 0) return `${hours}:${String(minutes).padStart(2, "0")}:${String(seconds).padStart(2, "0")}`;
  return `${String(minutes).padStart(2, "0")}:${String(seconds).padStart(2, "0")}`;
}

export function percent(downloaded: number, total: number): number {
  if (!total || total <= 0) return 0;
  return Math.min(100, Math.max(0, Math.floor((downloaded * 100) / total)));
}

export function progressRatio(task: Pick<Task, "downloaded_bytes" | "total_bytes">): number {
  if (task.total_bytes <= 0) return 0;
  return Math.min(1, Math.max(0, task.downloaded_bytes / task.total_bytes));
}

export function isActive(task: Pick<Task, "status">): boolean {
  return task.status === "downloading" || task.status === "probing" || task.status === "verifying";
}

export function statusLabel(status: string): string {
  switch (status) {
    case "queued":
      return "En cola";
    case "probing":
      return "Analizando";
    case "downloading":
      return "Descargando";
    case "verifying":
      return "Verificando";
    case "paused":
      return "Pausado";
    case "completed":
      return "Completado";
    case "failed":
      return "Error";
    case "cancelled":
      return "Cancelado";
    case "expired_link":
      return "Enlace expirado";
    case "pending_confirmation":
      return "Por confirmar";
    default:
      return status || "En cola";
  }
}

export type StatusKind = "active" | "paused" | "queued" | "completed" | "error" | "cancelled";

export function statusKind(status: string): StatusKind {
  switch (status) {
    case "downloading":
    case "probing":
    case "verifying":
      return "active";
    case "paused":
      return "paused";
    case "completed":
      return "completed";
    case "failed":
    case "expired_link":
      return "error";
    case "cancelled":
      return "cancelled";
    default:
      return "queued";
  }
}

export function basename(name: string): string {
  const trimmed = name.replace(/[\\/]+$/, "");
  const parts = trimmed.split(/[\\/]/);
  return parts[parts.length - 1] || trimmed;
}

export function hostFromUrl(raw: string): string {
  const trimmed = (raw || "").trim();
  if (trimmed.toLowerCase().startsWith("magnet:")) return "Enlace magnet";
  if (trimmed.toLowerCase().startsWith("http")) {
    try {
      return new URL(trimmed).hostname.replace(/^www\./, "");
    } catch {
      /* fallthrough */
    }
  }
  const withoutScheme = trimmed.split("://").pop() || trimmed;
  const host = withoutScheme.split("/")[0] || "";
  return host.replace(/^www\./, "");
}

export function truncateMiddle(value: string, max = 56): string {
  if (value.length <= max) return value;
  const dot = value.lastIndexOf(".");
  const keepTail = dot > max / 2 ? Math.min(value.length - dot, 10) : 6;
  return `${value.slice(0, max - keepTail - 1)}…${value.slice(value.length - keepTail)}`;
}

export function categoryFromFilename(name: string): string {
  const lower = basename(name).toLowerCase();
  const ext = lower.includes(".") ? lower.split(".").pop() || "" : "";
  if (["mp4", "mkv", "avi", "mov", "webm", "m4v", "flv", "ts", "wmv", "mpg", "mpeg", "3gp"].includes(ext)) return "video";
  if (["mp3", "flac", "wav", "m4a", "aac", "ogg", "opus", "wma"].includes(ext)) return "audio";
  if (["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "rtf", "odt", "epub", "csv"].includes(ext)) return "documento";
  if (["zip", "rar", "7z", "tar", "gz", "bz2", "xz", "zst", "iso", "cab"].includes(ext)) return "comprimido";
  if (["exe", "msi", "dmg", "pkg", "deb", "rpm", "apk", "appimage", "bat", "sh"].includes(ext)) return "programa";
  if (["jpg", "jpeg", "png", "gif", "webp", "bmp", "svg", "tiff", "heic"].includes(ext)) return "imagen";
  if (ext === "torrent") return "torrent";
  return "otros";
}

export function categoryLabel(category: string): string {
  switch (category) {
    case "video":
      return "Video";
    case "audio":
      return "Música";
    case "documento":
      return "Documentos";
    case "comprimido":
      return "Comprimidos";
    case "programa":
      return "Programas";
    case "imagen":
      return "Imágenes";
    case "torrent":
      return "Torrents";
    default:
      return "Otros";
  }
}

export function kindLabel(task: Pick<Task, "kind_label" | "category">): string {
  switch (task.kind_label) {
    case "Video":
      return "Video";
    case "Audio":
      return "Audio";
    case "Stream":
      return "Stream";
    case "Torrent":
      return "Torrent";
    case "Nube":
      return "Nube";
    case "Galería":
      return "Galería";
    default:
      break;
  }
  switch (task.category) {
    case "video":
      return "Video";
    case "audio":
      return "Audio";
    case "torrent":
      return "Torrent";
    case "imagen":
      return "Galería";
    default:
      return "Archivo";
  }
}

/** Filter key for sidebar status entries. */
export function matchesFilter(task: Task, filter: string): boolean {
  switch (filter) {
    case "all":
      return true;
    case "downloading":
      return isActive(task);
    case "queued":
      return task.status === "queued";
    case "completed":
      return task.status === "completed";
    case "incomplete":
      return task.status !== "completed" && task.status !== "cancelled";
    default:
      return task.category === filter;
  }
}

export function totalSpeed(tasks: Task[]): number {
  return tasks.filter((task) => task.status === "downloading").reduce((sum, task) => sum + (task.speed_bps || 0), 0);
}

export function speedLimitLabel(bps: number): string {
  if (!bps) return "Ilimitado";
  return formatBytes(bps);
}

import {
  type ConnectionState,
  DEFAULT_SETTINGS,
  type DetectedMedia,
  type ExtensionSettings,
  MAX_MEDIA_PER_TAB,
  type NativeMessagingMessage,
  type NativeMessagingResponse,
} from "./protocol.js";

/** Clasifica el error de sendNativeMessage en un estado claro para el popup. */
export function classifyNativeError(err: unknown): { state: ConnectionState; message: string } {
  const raw = err instanceof Error ? err.message : String(err ?? "");
  const text = raw.toLowerCase();
  if (
    text.includes("forbidden") ||
    text.includes("not allowed") ||
    text.includes("not permitted") ||
    text.includes("access to the specified native messaging host")
  ) {
    return { state: "unauthorized", message: "ID no autorizado" };
  }
  if (
    text.includes("not found") ||
    text.includes("no such native") ||
    text.includes("specified native messaging host") ||
    text.includes("does not exist")
  ) {
    return { state: "host_not_found", message: "Host no encontrado" };
  }
  return { state: "daemon_down", message: "Daemon no responde" };
}

/** Clasifica una respuesta del host nativo (ping) en un estado claro. */
export function classifyNativeResponse(resp: NativeMessagingResponse | null | undefined): {
  state: ConnectionState;
  message: string;
} {
  if (resp && !resp.error && (resp.ok === true || resp.daemon_running === true)) {
    return { state: "connected", message: "Conectado" };
  }
  if (resp?.code === "daemon_down" || resp?.error) {
    return { state: "daemon_down", message: "Daemon no responde" };
  }
  return { state: "daemon_down", message: "Daemon no responde" };
}

const STREAM_EXTENSIONS = new Set(["m3u8", "mpd"]);
const MEDIA_EXTENSIONS = new Set([
  "m3u8", "mpd", "mp4", "webm", "mkv", "mov", "avi", "mp3", "m4a", "flac", "wav", "ogg",
]);
const STREAM_MIME_PATTERNS = [
  "application/vnd.apple.mpegurl",
  "application/x-mpegurl",
  "audio/mpegurl",
  "application/dash+xml",
];
const MEDIA_MIME_PREFIXES = ["video/", "audio/"];

export function extractHostname(rawUrl: string): string | null {
  try {
    return new URL(rawUrl).hostname.toLowerCase();
  } catch {
    return null;
  }
}

export function extractExtension(rawUrl: string): string | null {
  try {
    const pathname = new URL(rawUrl).pathname;
    const base = pathname.split("/").pop() ?? "";
    const dot = base.lastIndexOf(".");
    if (dot <= 0 || dot === base.length - 1) return null;
    return base.slice(dot + 1).toLowerCase();
  } catch {
    return null;
  }
}

export function suggestFilenameFromUrl(rawUrl: string): string | null {
  try {
    const pathname = new URL(rawUrl).pathname;
    const last = pathname.split("/").filter(Boolean).pop();
    if (!last) return null;
    return decodeURIComponent(last);
  } catch {
    return null;
  }
}

export function isDomainExcluded(rawUrl: string, excludedDomains: string[]): boolean {
  const host = extractHostname(rawUrl);
  if (!host) return false;
  return excludedDomains.some((entry) => {
    const norm = entry.trim().toLowerCase().replace(/^\.+/, "");
    if (!norm) return false;
    return host === norm || host.endsWith(`.${norm}`);
  });
}

export function isStreamMedia(rawUrl: string, mimeType?: string | null): boolean {
  const ext = extractExtension(rawUrl);
  if (ext && STREAM_EXTENSIONS.has(ext)) return true;
  if (mimeType) {
    const mime = mimeType.split(";")[0].trim().toLowerCase();
    if (STREAM_MIME_PATTERNS.includes(mime)) return true;
  }
  return false;
}

export function isTrackableMedia(rawUrl: string, mimeType?: string | null): boolean {
  if (!/^https?:\/\//i.test(rawUrl)) return false;
  if (isStreamMedia(rawUrl, mimeType)) return true;
  const ext = extractExtension(rawUrl);
  if (ext && MEDIA_EXTENSIONS.has(ext)) return true;
  if (mimeType) {
    const mime = mimeType.split(";")[0].trim().toLowerCase();
    if (MEDIA_MIME_PREFIXES.some((prefix) => mime.startsWith(prefix))) return true;
  }
  return false;
}

export function shouldInterceptDownload(
  params: {
    url: string;
    filename?: string | null;
    fileSize?: number | null;
    bypassed?: boolean;
  },
  settings: ExtensionSettings = DEFAULT_SETTINGS,
): boolean {
  if (!settings.interceptEnabled || params.bypassed) return false;
  if (!/^https?:\/\//i.test(params.url)) return false;
  if (isDomainExcluded(params.url, settings.excludedDomains)) return false;

  if (
    typeof params.fileSize === "number" &&
    params.fileSize > 0 &&
    settings.minFileSizeBytes > 0 &&
    params.fileSize < settings.minFileSizeBytes
  ) {
    return false;
  }

  const normalizedExts = new Set(
    settings.interceptExtensions.map((e) => e.trim().toLowerCase().replace(/^\./, "")).filter(Boolean),
  );
  if (normalizedExts.size === 0) return true;

  const urlExt = extractExtension(params.url);
  const fileExt = params.filename ? extractExtension(`https://local/${params.filename}`) : null;
  if (urlExt && normalizedExts.has(urlExt)) return true;
  if (fileExt && normalizedExts.has(fileExt)) return true;

  return false;
}

export function formatCookiesHeader(cookies: Array<{ name: string; value: string }>): string | null {
  if (!cookies.length) return null;
  return cookies.map((c) => `${c.name}=${c.value}`).join("; ");
}

export function redactSensitiveHeaders(headers: Record<string, string>): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [key, value] of Object.entries(headers)) {
    const lower = key.toLowerCase();
    out[key] = lower === "authorization" || lower === "cookie" ? "[REDACTED]" : value;
  }
  return out;
}

export function buildNativePayload(input: {
  url: string;
  referrer?: string | null;
  cookies?: string | null;
  userAgent?: string | null;
  headers?: Record<string, string>;
  suggestedFilename?: string | null;
  isStream?: boolean;
  manifestUrl?: string | null;
  tabUrl?: string | null;
  tabTitle?: string | null;
}): NativeMessagingMessage {
  const isStream = Boolean(input.isStream ?? isStreamMedia(input.url));
  return {
    url: input.url,
    referrer: input.referrer ?? null,
    cookies: input.cookies ?? null,
    user_agent: input.userAgent ?? null,
    headers: { ...(input.headers ?? {}) },
    suggested_filename: input.suggestedFilename ?? suggestFilenameFromUrl(input.url),
    is_stream: isStream,
    manifest_url: input.manifestUrl ?? (isStream ? input.url : null),
    tab_url: input.tabUrl ?? null,
    tab_title: input.tabTitle ?? null,
  };
}

/**
 * Regla UX crítica: solo cancelar la descarga del navegador si el host nativo
 * confirma aceptación explícita (`ok: true` o `queued: true`) sin error.
 */
export function shouldCancelBrowserDownload(
  response: NativeMessagingResponse | null | undefined,
): boolean {
  if (!response || typeof response !== "object") return false;
  if (response.error) return false;
  return response.ok === true || response.queued === true;
}

/** Caché acotada de medios detectados por pestaña. */
export class TabMediaCache {
  private readonly store = new Map<number, DetectedMedia[]>();
  private readonly maxPerTab: number;

  constructor(maxPerTab: number = MAX_MEDIA_PER_TAB) {
    this.maxPerTab = Math.max(1, maxPerTab);
  }

  add(item: DetectedMedia): DetectedMedia[] {
    const list = this.store.get(item.tabId) ?? [];
    const existingIdx = list.findIndex((entry) => entry.url === item.url);
    if (existingIdx >= 0) {
      list[existingIdx] = { ...list[existingIdx], ...item };
    } else {
      list.unshift(item);
      if (list.length > this.maxPerTab) {
        list.length = this.maxPerTab;
      }
    }
    this.store.set(item.tabId, list);
    return list;
  }

  get(tabId: number): DetectedMedia[] {
    return [...(this.store.get(tabId) ?? [])];
  }

  clear(tabId: number): void {
    this.store.delete(tabId);
  }
}

export function normalizeSettings(raw: Partial<ExtensionSettings> | null | undefined): ExtensionSettings {
  if (!raw || typeof raw !== "object") return { ...DEFAULT_SETTINGS };
  return {
    interceptEnabled:
      typeof raw.interceptEnabled === "boolean" ? raw.interceptEnabled : DEFAULT_SETTINGS.interceptEnabled,
    floatingButtonEnabled:
      typeof raw.floatingButtonEnabled === "boolean"
        ? raw.floatingButtonEnabled
        : DEFAULT_SETTINGS.floatingButtonEnabled,
    minFileSizeBytes:
      typeof raw.minFileSizeBytes === "number" && Number.isFinite(raw.minFileSizeBytes) && raw.minFileSizeBytes >= 0
        ? Math.floor(raw.minFileSizeBytes)
        : DEFAULT_SETTINGS.minFileSizeBytes,
    interceptExtensions: Array.isArray(raw.interceptExtensions)
      ? raw.interceptExtensions.map((e) => String(e).trim().toLowerCase().replace(/^\./, "")).filter(Boolean)
      : [...DEFAULT_SETTINGS.interceptExtensions],
    excludedDomains: Array.isArray(raw.excludedDomains)
      ? raw.excludedDomains.map((d) => String(d).trim().toLowerCase()).filter(Boolean)
      : [...DEFAULT_SETTINGS.excludedDomains],
  };
}

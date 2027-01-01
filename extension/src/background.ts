import {
  buildNativePayload,
  classifyNativeError,
  classifyNativeResponse,
  formatCookiesHeader,
  isStreamMedia,
  isTrackableMedia,
  normalizeSettings,
  shouldCancelBrowserDownload,
  shouldInterceptDownload,
  suggestFilenameFromUrl,
  TabMediaCache,
} from "./shared/filters.js";
import {
  type BrowserStateSnapshot,
  type ConnectionStatus,
  DEFAULT_SETTINGS,
  type DetectedMedia,
  type ExtensionSettings,
  getWebExt,
  NATIVE_HOST_NAME,
  type NativeMessagingResponse,
  type RuntimeRequest,
} from "./shared/protocol.js";

const SETTINGS_KEY = "ndm.settings";
const MAX_RECENT_HEADERS = 200;

const webext = getWebExt();
const mediaCache = new TabMediaCache();
const recentRequestHeaders = new Map<string, Record<string, string>>();
const bypassedUrls = new Set<string>();

let currentSettings: ExtensionSettings = { ...DEFAULT_SETTINGS };

async function loadSettings(): Promise<ExtensionSettings> {
  const stored = await webext.storage.local.get(SETTINGS_KEY);
  currentSettings = normalizeSettings(stored[SETTINGS_KEY] as Partial<ExtensionSettings> | undefined);
  return currentSettings;
}

async function saveSettings(patch: Partial<ExtensionSettings>): Promise<ExtensionSettings> {
  currentSettings = normalizeSettings({ ...currentSettings, ...patch });
  await webext.storage.local.set({ [SETTINGS_KEY]: currentSettings });
  return currentSettings;
}

function recordRequestHeaders(requestId: string, headers?: Array<{ name: string; value?: string }>): void {
  if (!headers?.length) return;
  const map: Record<string, string> = {};
  for (const h of headers) {
    if (h.value !== undefined) {
      map[h.name] = h.value;
    }
  }
  recentRequestHeaders.set(requestId, map);
  if (recentRequestHeaders.size > MAX_RECENT_HEADERS) {
    const oldest = recentRequestHeaders.keys().next().value;
    if (oldest !== undefined) recentRequestHeaders.delete(oldest);
  }
}

function findHeader(headers: Record<string, string>, name: string): string | null {
  const target = name.toLowerCase();
  for (const [k, v] of Object.entries(headers)) {
    if (k.toLowerCase() === target) return v;
  }
  return null;
}

async function updateBadge(tabId: number): Promise<void> {
  const count = mediaCache.get(tabId).length;
  await webext.action.setBadgeText({ tabId, text: count > 0 ? String(count) : "" });
  if (count > 0) {
    await webext.action.setBadgeBackgroundColor({ tabId, color: "#4A90E2" });
  }
}

async function sendToNativeHost(payload: unknown): Promise<NativeMessagingResponse | null> {
  try {
    return await webext.runtime.sendNativeMessage(NATIVE_HOST_NAME, payload);
  } catch {
    return null;
  }
}

function currentExtensionId(): string {
  return typeof webext.runtime.id === "string" ? webext.runtime.id : "";
}

/**
 * Diagnostica la conexión real: distingue host ausente, ID no autorizado y
 * daemon caído/no responde. Nunca etiqueta todo como «Daemon apagado».
 */
async function probeConnection(): Promise<ConnectionStatus> {
  const extensionId = currentExtensionId();
  try {
    const resp = await webext.runtime.sendNativeMessage(NATIVE_HOST_NAME, { type: "ping" });
    const classified = classifyNativeResponse(resp);
    return { state: classified.state, message: classified.message, extensionId };
  } catch (err) {
    const classified = classifyNativeError(err);
    return { state: classified.state, message: classified.message, extensionId };
  }
}

async function sendDownloadToHost(params: {
  url: string;
  referrer?: string | null;
  headers?: Record<string, string>;
  suggestedFilename?: string | null;
  isStream?: boolean;
  manifestUrl?: string | null;
  tabId?: number;
}): Promise<NativeMessagingResponse | null> {
  let tabUrl: string | null = null;
  let tabTitle: string | null = null;
  if (typeof params.tabId === "number" && params.tabId >= 0) {
    try {
      const tab = await webext.tabs.get(params.tabId);
      tabUrl = tab.url ?? null;
      tabTitle = tab.title ?? null;
    } catch {
      // Tab may have closed.
    }
  }

  let cookieHeader: string | null = null;
  try {
    const cookies = await webext.cookies.getAll({ url: params.url });
    cookieHeader = formatCookiesHeader(cookies);
  } catch {
    cookieHeader = null;
  }

  const headers = params.headers ?? {};
  const referrer = params.referrer ?? findHeader(headers, "referer") ?? tabUrl;
  const userAgent = findHeader(headers, "user-agent") ?? navigator.userAgent ?? null;
  const payload = buildNativePayload({
    url: params.url,
    referrer,
    cookies: cookieHeader,
    userAgent,
    headers,
    suggestedFilename: params.suggestedFilename ?? null,
    isStream: params.isStream,
    manifestUrl: params.manifestUrl ?? null,
    tabUrl,
    tabTitle,
  });

  return sendToNativeHost(payload);
}

async function setupContextMenus(): Promise<void> {
  await webext.contextMenus.removeAll();
  webext.contextMenus.create({
    id: "ndm-download-link",
    title: "Descargar con Nexus Download Manager",
    contexts: ["link", "video", "audio", "image"],
  });
  webext.contextMenus.create({
    id: "ndm-download-all",
    title: "Descargar todos los enlaces de esta página",
    contexts: ["page"],
  });
  webext.contextMenus.create({
    id: "ndm-download-media",
    title: "Descargar medios (video/audio/imágenes/PDF)",
    contexts: ["page"],
  });
}

webext.runtime.onInstalled.addListener(() => {
  void loadSettings();
  void setupContextMenus();
});

webext.downloads.onCreated.addListener((item) => {
  void (async () => {
    await loadSettings();
    const url = item.finalUrl || item.url;
    const bypassed = bypassedUrls.has(url);
    if (bypassed) bypassedUrls.delete(url);

    const fileSize = item.totalBytes && item.totalBytes > 0 ? item.totalBytes : item.fileSize ?? null;
    if (
      !shouldInterceptDownload(
        { url, filename: item.filename ?? null, fileSize, bypassed },
        currentSettings,
      )
    ) {
      return;
    }

    const response = await sendDownloadToHost({
      url,
      referrer: item.referrer ?? null,
      suggestedFilename: item.filename ?? null,
      isStream: isStreamMedia(url, item.mime ?? null),
    });

    // Regla UX crítica: solo cancelar si el host nativo confirmó aceptación.
    if (shouldCancelBrowserDownload(response)) {
      try {
        await webext.downloads.cancel(item.id);
        await webext.downloads.erase({ id: item.id });
      } catch {
        // Ignore if download already finished.
      }
    }
  })();
});

// Modo observación (sin webRequestBlocking): compatibilidad total con Chrome MV3.
webext.webRequest.onBeforeSendHeaders.addListener(
  (details) => {
    if (details.tabId < 0) return;
    recordRequestHeaders(details.requestId, details.requestHeaders);
  },
  { urls: ["http://*/*", "https://*/*"] },
  ["requestHeaders"],
);

webext.webRequest.onHeadersReceived.addListener(
  (details) => {
    if (details.tabId < 0) return;
    const respHeaders: Record<string, string> = {};
    for (const h of details.responseHeaders ?? []) {
      if (h.value !== undefined) respHeaders[h.name] = h.value;
    }
    const contentType = findHeader(respHeaders, "content-type");
    if (!isTrackableMedia(details.url, contentType)) return;

    const reqHeaders = recentRequestHeaders.get(details.requestId) ?? {};
    const contentLengthRaw = findHeader(respHeaders, "content-length");
    const sizeBytes = contentLengthRaw ? Number.parseInt(contentLengthRaw, 10) : null;
    const isStream = isStreamMedia(details.url, contentType);

    const media: DetectedMedia = {
      url: details.url,
      mimeType: contentType ? contentType.split(";")[0].trim() : null,
      isStream,
      manifestUrl: isStream ? details.url : null,
      filename: suggestFilenameFromUrl(details.url),
      tabId: details.tabId,
      tabUrl: null,
      tabTitle: null,
      referrer: findHeader(reqHeaders, "referer"),
      headers: reqHeaders,
      sizeBytes: Number.isFinite(sizeBytes) ? sizeBytes : null,
      detectedAt: Date.now(),
    };

    mediaCache.add(media);
    void updateBadge(details.tabId);
  },
  { urls: ["http://*/*", "https://*/*"] },
  ["responseHeaders"],
);

webext.tabs.onRemoved.addListener((tabId) => {
  mediaCache.clear(tabId);
});

webext.contextMenus.onClicked.addListener((info, tab) => {
  void (async () => {
    const tabId = tab?.id;
    if (info.menuItemId === "ndm-download-link") {
      const targetUrl = info.linkUrl || info.srcUrl || info.pageUrl;
      if (targetUrl) {
        await sendDownloadToHost({ url: targetUrl, referrer: info.pageUrl ?? null, tabId });
      }
      return;
    }

    if (
      typeof tabId === "number" &&
      (info.menuItemId === "ndm-download-all" || info.menuItemId === "ndm-download-media")
    ) {
      const mode = info.menuItemId === "ndm-download-media" ? "media" : "all";
      const response = (await webext.tabs.sendMessage(tabId, {
        type: "get-page-links",
        mode,
      })) as { urls?: string[] } | undefined;
      for (const url of response?.urls ?? []) {
        await sendDownloadToHost({ url, referrer: tab?.url ?? null, tabId });
      }
    }
  })();
});

webext.runtime.onMessage.addListener((message: RuntimeRequest, sender, sendResponse) => {
  void (async () => {
    switch (message.type) {
      case "ping": {
        const connection = await probeConnection();
        sendResponse({ connected: connection.state === "connected", connection });
        return;
      }
      case "get-queue": {
        let tasks: unknown[] = [];
        try {
          const resp = (await webext.runtime.sendNativeMessage(NATIVE_HOST_NAME, {
            type: "queue",
          })) as NativeMessagingResponse & { tasks?: unknown };
          if (Array.isArray(resp.tasks)) tasks = resp.tasks;
        } catch {
          tasks = [];
        }
        sendResponse({ ok: true, tasks });
        return;
      }
      case "get-state": {
        await loadSettings();
        const tabId = message.tabId ?? sender.tab?.id ?? null;
        const connection = await probeConnection();
        const snapshot: BrowserStateSnapshot = {
          connected: connection.state === "connected",
          connection,
          settings: currentSettings,
          media: typeof tabId === "number" ? mediaCache.get(tabId) : [],
          tabId,
        };
        sendResponse(snapshot);
        return;
      }
      case "update-settings": {
        const settings = await saveSettings(message.settings);
        sendResponse({ settings });
        return;
      }
      case "download-url": {
        const resp = await sendDownloadToHost({
          url: message.url,
          tabId: message.tabId ?? sender.tab?.id,
          suggestedFilename: message.filename ?? null,
          isStream: message.isStream,
          manifestUrl: message.manifestUrl ?? null,
          referrer: message.referrer ?? null,
          headers: message.headers,
        });
        sendResponse({ ok: shouldCancelBrowserDownload(resp), response: resp });
        return;
      }
      case "clear-media": {
        mediaCache.clear(message.tabId);
        await updateBadge(message.tabId);
        sendResponse({ ok: true });
        return;
      }
      case "bypass-next": {
        bypassedUrls.add(message.url);
        sendResponse({ ok: true });
        return;
      }
      default:
        sendResponse({ ok: false });
    }
  })();
  return true;
});

void loadSettings();
void setupContextMenus();

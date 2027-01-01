/**
 * Contrato compartido con schemas/native_messaging.json y browser_bridge.py.
 */
export const NATIVE_HOST_NAME = "com.ndm.bridge";

export const MAX_MEDIA_PER_TAB = 50;

export interface NativeMessagingMessage {
  url: string;
  referrer: string | null;
  cookies: string | null;
  user_agent: string | null;
  headers: Record<string, string>;
  suggested_filename: string | null;
  is_stream: boolean;
  manifest_url: string | null;
  tab_url: string | null;
  tab_title: string | null;
}

export interface NativeMessagingResponse {
  ok?: boolean;
  queued?: boolean;
  daemon_running?: boolean;
  host_name?: string;
  task_id?: string;
  status?: string;
  code?: string;
  result?: unknown;
  error?: string;
}

export type ConnectionState =
  | "connected"
  | "host_not_found"
  | "unauthorized"
  | "daemon_down"
  | "unknown_error";

export interface ConnectionStatus {
  state: ConnectionState;
  message: string;
  extensionId: string;
}

export interface ExtensionSettings {
  interceptEnabled: boolean;
  floatingButtonEnabled: boolean;
  minFileSizeBytes: number;
  interceptExtensions: string[];
  excludedDomains: string[];
}

export const DEFAULT_SETTINGS: ExtensionSettings = {
  interceptEnabled: true,
  floatingButtonEnabled: true,
  minFileSizeBytes: 0,
  interceptExtensions: [
    "zip", "rar", "7z", "tar", "gz", "xz", "bz2",
    "iso", "img", "dmg", "exe", "msi", "deb", "rpm", "appimage", "apk",
    "pdf", "epub",
    "mp4", "mkv", "webm", "mov", "avi", "m3u8", "mpd",
    "mp3", "m4a", "flac", "wav", "ogg",
  ],
  excludedDomains: [],
};

export interface DetectedMedia {
  url: string;
  mimeType: string | null;
  isStream: boolean;
  manifestUrl: string | null;
  filename: string | null;
  tabId: number;
  tabUrl: string | null;
  tabTitle: string | null;
  referrer: string | null;
  headers: Record<string, string>;
  sizeBytes: number | null;
  detectedAt: number;
}

export type RuntimeRequest =
  | { type: "ping" }
  | { type: "get-queue" }
  | { type: "get-state"; tabId?: number }
  | { type: "update-settings"; settings: Partial<ExtensionSettings> }
  | { type: "download-url"; url: string; tabId?: number; filename?: string | null; isStream?: boolean; manifestUrl?: string | null; referrer?: string | null; headers?: Record<string, string> }
  | { type: "clear-media"; tabId: number }
  | { type: "get-page-links"; mode: "all" | "media" }
  | { type: "bypass-next"; url: string };

export interface BrowserStateSnapshot {
  connected: boolean;
  connection: ConnectionStatus;
  settings: ExtensionSettings;
  media: DetectedMedia[];
  tabId: number | null;
}

/** Minimal typed cross-browser WebExtension API surface (Chrome / Firefox / Safari). */
export interface WebExtensionAPI {
  runtime: {
    id?: string;
    sendNativeMessage(hostName: string, message: unknown): Promise<NativeMessagingResponse>;
    sendMessage(message: RuntimeRequest): Promise<unknown>;
    onMessage: {
      addListener(
        listener: (
          message: RuntimeRequest,
          sender: { tab?: { id?: number; url?: string; title?: string } },
          sendResponse: (response?: unknown) => void,
        ) => boolean | void,
      ): void;
    };
    onInstalled: {
      addListener(listener: () => void): void;
    };
    lastError?: { message?: string };
  };
  downloads: {
    onCreated: {
      addListener(
        listener: (item: {
          id: number;
          url: string;
          finalUrl?: string;
          filename?: string;
          referrer?: string;
          fileSize?: number;
          totalBytes?: number;
          mime?: string;
        }) => void,
      ): void;
    };
    cancel(downloadId: number): Promise<void>;
    erase(query: { id: number }): Promise<number[]>;
  };
  cookies: {
    getAll(details: { url: string }): Promise<Array<{ name: string; value: string }>>;
  };
  webRequest: {
    onBeforeSendHeaders: {
      addListener(
        listener: (details: {
          tabId: number;
          url: string;
          requestId: string;
          requestHeaders?: Array<{ name: string; value?: string }>;
        }) => void,
        filter: { urls: string[] },
        extraInfoSpec?: string[],
      ): void;
    };
    onHeadersReceived: {
      addListener(
        listener: (details: {
          tabId: number;
          url: string;
          requestId: string;
          responseHeaders?: Array<{ name: string; value?: string }>;
        }) => void,
        filter: { urls: string[] },
        extraInfoSpec?: string[],
      ): void;
    };
  };
  contextMenus: {
    removeAll(): Promise<void>;
    create(props: { id: string; title: string; contexts: string[] }): void;
    onClicked: {
      addListener(
        listener: (
          info: { menuItemId: string | number; linkUrl?: string; srcUrl?: string; pageUrl?: string },
          tab?: { id?: number; url?: string; title?: string },
        ) => void,
      ): void;
    };
  };
  storage: {
    local: {
      get(keys: string | string[]): Promise<Record<string, unknown>>;
      set(items: Record<string, unknown>): Promise<void>;
    };
  };
  tabs: {
    query(queryInfo: { active?: boolean; currentWindow?: boolean }): Promise<Array<{ id?: number; url?: string; title?: string }>>;
    get(tabId: number): Promise<{ id?: number; url?: string; title?: string }>;
    sendMessage(tabId: number, message: unknown): Promise<unknown>;
    onRemoved: {
      addListener(listener: (tabId: number) => void): void;
    };
  };
  action: {
    setBadgeText(details: { text: string; tabId?: number }): Promise<void>;
    setBadgeBackgroundColor(details: { color: string; tabId?: number }): Promise<void>;
  };
}

export function getWebExt(): WebExtensionAPI {
  const g = globalThis as unknown as { browser?: WebExtensionAPI; chrome?: WebExtensionAPI };
  if (g.browser) {
    return g.browser;
  }
  if (g.chrome) {
    return g.chrome;
  }
  throw new Error("WebExtension API not available");
}

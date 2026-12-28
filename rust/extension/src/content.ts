import {
  type BrowserStateSnapshot,
  getWebExt,
  type RuntimeRequest,
} from "./shared/protocol.js";

const webext = getWebExt();
const BUTTON_ID = "udm-floating-btn";
const MEDIA_EXT_RE = /\.(mp4|webm|mkv|mov|avi|m3u8|mpd|mp3|m4a|flac|wav|ogg|pdf|png|jpe?g|gif|webp)(\?|#|$)/i;

let dismissed = false;
let floatingEnabled = true;

function collectPageUrls(mode: "all" | "media"): string[] {
  const urls = new Set<string>();
  const add = (raw: string | null | undefined) => {
    if (!raw) return;
    try {
      const abs = new URL(raw, location.href).href;
      if (/^https?:\/\//i.test(abs)) {
        if (mode === "all" || MEDIA_EXT_RE.test(abs)) {
          urls.add(abs);
        }
      }
    } catch {
      // Ignore malformed URLs.
    }
  };

  if (mode === "all") {
    for (const a of document.querySelectorAll<HTMLAnchorElement>("a[href]")) add(a.href);
  } else {
    for (const el of document.querySelectorAll<HTMLVideoElement | HTMLAudioElement | HTMLImageElement>(
      "video[src], audio[src], img[src]",
    )) {
      add(el.currentSrc || el.src);
    }
    for (const source of document.querySelectorAll<HTMLSourceElement>("source[src]")) add(source.src);
    for (const a of document.querySelectorAll<HTMLAnchorElement>("a[href]")) add(a.href);
  }
  return [...urls];
}

function removeFloatingButton(): void {
  document.getElementById(BUTTON_ID)?.remove();
}

function renderFloatingButton(video: HTMLVideoElement, mediaUrl: string): void {
  if (dismissed || !floatingEnabled || document.getElementById(BUTTON_ID)) return;

  const rect = video.getBoundingClientRect();
  if (rect.width < 120 || rect.height < 80) return;

  const container = document.createElement("div");
  container.id = BUTTON_ID;
  container.style.cssText = [
    "position:fixed",
    `top:${Math.max(8, rect.top + 8)}px`,
    `left:${Math.max(8, rect.left + 8)}px`,
    "z-index:2147483647",
    "display:flex",
    "align-items:center",
    "gap:6px",
    "padding:5px 9px",
    "border-radius:6px",
    "background:#2D2D2D",
    "color:#F0F0F0",
    "border:1px solid #4A90E2",
    "font:12px/1.2 -apple-system,BlinkMacSystemFont,Segoe UI,Roboto,sans-serif",
  ].join(";");

  const dlBtn = document.createElement("button");
  dlBtn.type = "button";
  dlBtn.textContent = "Descargar con Ultra Download Manager";
  dlBtn.style.cssText =
    "background:#4A90E2;color:#F0F0F0;border:none;border-radius:4px;padding:3px 7px;cursor:pointer;font-size:11px;";
  dlBtn.addEventListener("click", (ev) => {
    ev.stopPropagation();
    void webext.runtime.sendMessage({
      type: "download-url",
      url: mediaUrl,
      referrer: location.href,
    });
  });

  const closeBtn = document.createElement("button");
  closeBtn.type = "button";
  closeBtn.textContent = "×";
  closeBtn.title = "Ocultar";
  closeBtn.style.cssText =
    "background:transparent;color:#A0A0A0;border:none;cursor:pointer;font-size:14px;padding:0 2px;";
  closeBtn.addEventListener("click", (ev) => {
    ev.stopPropagation();
    dismissed = true;
    removeFloatingButton();
  });

  container.append(dlBtn, closeBtn);
  document.documentElement.append(container);
}

async function checkForVideoButton(): Promise<void> {
  if (dismissed) return;
  const video = document.querySelector<HTMLVideoElement>("video");
  if (!video) {
    removeFloatingButton();
    return;
  }

  try {
    const state = (await webext.runtime.sendMessage({ type: "get-state" })) as BrowserStateSnapshot;
    floatingEnabled = state.settings.floatingButtonEnabled;
    if (!floatingEnabled) {
      removeFloatingButton();
      return;
    }
    const mediaUrl = state.media[0]?.url || video.currentSrc || video.src;
    if (mediaUrl && /^https?:\/\//i.test(mediaUrl)) {
      renderFloatingButton(video, mediaUrl);
    }
  } catch {
    // Background worker unavailable.
  }
}

// Alt + click bypasses interception for a single link.
document.addEventListener(
  "click",
  (event) => {
    if (!event.altKey) return;
    const anchor = (event.target as Element | null)?.closest<HTMLAnchorElement>("a[href]");
    if (!anchor?.href) return;
    void webext.runtime.sendMessage({ type: "bypass-next", url: anchor.href });
  },
  true,
);

webext.runtime.onMessage.addListener((message: RuntimeRequest, _sender, sendResponse) => {
  if (message.type === "get-page-links") {
    sendResponse({ urls: collectPageUrls(message.mode) });
  }
});

void checkForVideoButton();

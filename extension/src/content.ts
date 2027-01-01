import {
  type BrowserStateSnapshot,
  type DetectedMedia,
  getWebExt,
  type RuntimeRequest,
} from "./shared/protocol.js";

const webext = getWebExt();
const BUTTON_ID = "ndm-floating-btn";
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

function renderFloatingButton(video: HTMLVideoElement, mediaItems: DetectedMedia[], fallbackUrl: string): void {
  if (dismissed || !floatingEnabled || document.getElementById(BUTTON_ID)) return;

  const rect = video.getBoundingClientRect();
  if (rect.width < 120 || rect.height < 80) return;

  const primaryUrl = mediaItems[0]?.url || fallbackUrl;
  const container = document.createElement("div");
  container.id = BUTTON_ID;
  container.setAttribute("role", "group");
  container.setAttribute("aria-label", "Nexus Download Manager");
  container.style.cssText = [
    "position:fixed",
    `top:${Math.max(10, rect.top + 10)}px`,
    `left:${Math.max(10, rect.left + 10)}px`,
    "z-index:2147483647",
    "display:inline-flex",
    "align-items:center",
    "gap:2px",
    "padding:4px",
    "border-radius:9px",
    "background:#111318",
    "color:#e4e5ee",
    "border:1px solid #434655",
    "font:600 11px/1.2 -apple-system,BlinkMacSystemFont,Segoe UI,Roboto,sans-serif",
    "box-shadow:0 3px 12px rgba(0,0,0,0.3)",
  ].join(";");

  const dlBtn = document.createElement("button");
  dlBtn.type = "button";
  dlBtn.title = "Descargar con Nexus Download Manager";
  dlBtn.style.cssText =
    "display:inline-flex;align-items:center;gap:6px;background:transparent;color:#e4e5ee;border:none;border-radius:6px;padding:4px 7px;cursor:pointer;font:inherit;transition:background 0.12s ease;";
  dlBtn.addEventListener("mouseenter", () => {
    dlBtn.style.background = "#1e2025";
  });
  dlBtn.addEventListener("mouseleave", () => {
    dlBtn.style.background = "transparent";
  });

  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("viewBox", "0 0 16 16");
  svg.setAttribute("width", "13");
  svg.setAttribute("height", "13");
  svg.setAttribute("fill", "none");
  const path = document.createElementNS("http://www.w3.org/2000/svg", "path");
  path.setAttribute("d", "M8 2.5v7.5m0 0-3-3m3 3 3-3M3.5 12.5h9");
  path.setAttribute("stroke", "currentColor");
  path.setAttribute("stroke-width", "1.6");
  path.setAttribute("stroke-linecap", "round");
  path.setAttribute("stroke-linejoin", "round");
  svg.append(path);

  const label = document.createElement("span");
  const defaultLabel = mediaItems.length > 1 ? `Descargar (${mediaItems.length})` : "Descargar";
  label.textContent = defaultLabel;
  dlBtn.append(svg, label);

  let sentTimer: number | undefined;
  dlBtn.addEventListener("click", (ev) => {
    ev.stopPropagation();
    void webext.runtime
      .sendMessage({
        type: "download-url",
        url: primaryUrl,
        referrer: location.href,
      })
      .then(() => {
        label.textContent = "Enviado";
        dlBtn.style.background = "rgba(34,197,94,0.2)";
        if (sentTimer !== undefined) window.clearTimeout(sentTimer);
        sentTimer = window.setTimeout(() => {
          label.textContent = defaultLabel;
          dlBtn.style.background = "transparent";
        }, 1500);
      })
      .catch(() => {});
  });

  const closeBtn = document.createElement("button");
  closeBtn.type = "button";
  closeBtn.textContent = "×";
  closeBtn.title = "Ocultar en esta pestaña";
  closeBtn.setAttribute("aria-label", "Ocultar botón en esta pestaña");
  closeBtn.style.cssText =
    "background:transparent;color:#a9abb8;border:none;cursor:pointer;font-size:15px;line-height:1;padding:3px 6px;border-radius:6px;transition:background 0.12s ease,color 0.12s ease;";
  closeBtn.addEventListener("mouseenter", () => {
    closeBtn.style.background = "#1e2025";
    closeBtn.style.color = "#e4e5ee";
  });
  closeBtn.addEventListener("mouseleave", () => {
    closeBtn.style.background = "transparent";
    closeBtn.style.color = "#a9abb8";
  });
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
      renderFloatingButton(video, state.media, mediaUrl);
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

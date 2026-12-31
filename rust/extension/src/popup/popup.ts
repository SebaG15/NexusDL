import {
  type BrowserStateSnapshot,
  type ConnectionStatus,
  type DetectedMedia,
  getWebExt,
} from "../shared/protocol.js";

const webext = getWebExt();

const statusBadge = document.getElementById("status-badge") as HTMLElement;
const statusText = document.getElementById("status-text") as HTMLElement;
const connectionDetail = document.getElementById("connection-detail") as HTMLElement;
const connectionMessage = document.getElementById("connection-message") as HTMLElement;
const copyIdBtn = document.getElementById("copy-id-btn") as HTMLButtonElement;
const toggleIntercept = document.getElementById("toggle-intercept") as HTMLInputElement;
const toggleFloating = document.getElementById("toggle-floating") as HTMLInputElement;
const mediaCount = document.getElementById("media-count") as HTMLElement;
const mediaList = document.getElementById("media-list") as HTMLUListElement;
const downloadAllBtn = document.getElementById("download-all-btn") as HTMLButtonElement;
const clearMediaBtn = document.getElementById("clear-media") as HTMLButtonElement;
const minSizeInput = document.getElementById("min-size-kb") as HTMLInputElement;
const extensionsInput = document.getElementById("extensions-input") as HTMLTextAreaElement;
const excludedDomainsInput = document.getElementById("excluded-domains-input") as HTMLTextAreaElement;
const domainAddInput = document.getElementById("domain-add-input") as HTMLInputElement;
const domainAddBtn = document.getElementById("domain-add-btn") as HTMLButtonElement;
const domainChips = document.getElementById("domain-chips") as HTMLUListElement;
const saveSettingsBtn = document.getElementById("save-settings") as HTMLButtonElement;
const saveFeedback = document.getElementById("save-feedback") as HTMLElement;
const openAppBtn = document.getElementById("open-app-btn") as HTMLButtonElement;
const toast = document.getElementById("toast") as HTMLElement;

const EMPTY_ICON = `<svg viewBox="0 0 20 20" width="18" height="18" fill="none" aria-hidden="true"><path d="M3.5 6.5h13M5 6.5l.8 8.2a1.5 1.5 0 0 0 1.5 1.3h5.4a1.5 1.5 0 0 0 1.5-1.3l.8-8.2M8 6.5V4.8A1.3 1.3 0 0 1 9.3 3.5h1.4A1.3 1.3 0 0 1 12 4.8v1.7" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>`;
const COPY_ICON = `<svg viewBox="0 0 16 16" width="14" height="14" fill="none" aria-hidden="true"><rect x="5.2" y="5.2" width="8" height="8" rx="1.4" stroke="currentColor" stroke-width="1.3"/><path d="M3.2 10.3V3.9c0-.4.3-.7.7-.7h6.4" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/></svg>`;
const CHECK_ICON = `<svg viewBox="0 0 16 16" width="14" height="14" fill="none" aria-hidden="true"><path d="m3.4 8.4 2.8 2.8 6.4-6.4" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>`;
const MEDIA_ICONS: Record<string, string> = {
  video: `<svg viewBox="0 0 20 20" width="16" height="16" fill="none" aria-hidden="true"><rect x="2.5" y="4" width="15" height="12" rx="2" stroke="currentColor" stroke-width="1.4"/><path d="m8.3 7.3 4.2 2.7-4.2 2.7V7.3Z" fill="currentColor"/></svg>`,
  audio: `<svg viewBox="0 0 20 20" width="16" height="16" fill="none" aria-hidden="true"><path d="M8 14.3V5.8l7-1.4v8.3" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/><circle cx="5.9" cy="14.5" r="2.1" stroke="currentColor" stroke-width="1.4"/><circle cx="12.9" cy="12.9" r="2.1" stroke="currentColor" stroke-width="1.4"/></svg>`,
  stream: `<svg viewBox="0 0 20 20" width="16" height="16" fill="none" aria-hidden="true"><path d="M3.2 6.2a10.6 10.6 0 0 1 13.6 0M5.4 9a7.2 7.2 0 0 1 9.2 0M7.7 11.9a3.6 3.6 0 0 1 4.6 0" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/><circle cx="10" cy="15" r="1.1" fill="currentColor"/></svg>`,
};

let activeTabId: number | null = null;
let currentMedia: DetectedMedia[] = [];
let excludedDomains: string[] = [];
let currentConnection: ConnectionStatus = {
  state: "unknown_error",
  message: "Comprobando…",
  extensionId: "",
};
let toastTimer: number | undefined;

function showToast(message: string, isError = false): void {
  toast.textContent = message;
  toast.className = isError ? "toast error" : "toast";
  toast.hidden = false;
  if (toastTimer !== undefined) {
    window.clearTimeout(toastTimer);
  }
  toastTimer = window.setTimeout(() => {
    toast.hidden = true;
  }, 1900);
}

async function copyText(value: string): Promise<boolean> {
  try {
    if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
      await navigator.clipboard.writeText(value);
      return true;
    }
  } catch {
    // Clipboard permission can be denied on some hosts.
  }
  return false;
}

function formatBytes(bytes: number | null): string {
  if (!bytes || bytes <= 0) return "";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function hostFromUrl(raw: string): string {
  try {
    return new URL(raw).hostname.replace(/^www\./, "");
  } catch {
    return "";
  }
}

function mediaKindInfo(item: DetectedMedia): { label: string; cls: string } {
  const mime = (item.mimeType || "").toLowerCase();
  const url = item.url.toLowerCase();
  if (item.isStream || /\.m3u8(\?|#|$)/.test(url) || /\.mpd(\?|#|$)/.test(url)) {
    return { label: "Stream", cls: "stream" };
  }
  if (mime.startsWith("audio/") || /\.(mp3|m4a|flac|wav|ogg|opus)(\?|#|$)/.test(url)) {
    return { label: "Audio", cls: "audio" };
  }
  return { label: "Video", cls: "video" };
}

function renderConnection(connection: ConnectionStatus): void {
  currentConnection = connection;
  const labels: Record<string, string> = {
    connected: "Conectado",
    host_not_found: "Host no encontrado",
    unauthorized: "ID no autorizado",
    daemon_down: "App cerrada",
    unknown_error: "Sin conexión",
  };
  const label = labels[connection.state] ?? "Sin conexión";
  statusText.textContent = label;
  statusBadge.className = `badge ${
    connection.state === "connected" ? "online" : connection.state === "unauthorized" ? "warn" : "offline"
  }`;

  if (connection.state === "connected") {
    statusBadge.title = "Conexión activa con Nexus Download Manager";
    connectionDetail.hidden = true;
    connectionMessage.textContent = "";
    return;
  }

  connectionDetail.hidden = false;
  const hints: Record<string, string> = {
    host_not_found:
      "El puente nativo com.nexusdm.bridge no está registrado en este navegador. Abre Nexus Download Manager → Opciones → Navegador → Registrar navegadores.",
    unauthorized:
      `El ID ${connection.extensionId || "(desconocido)"} no está autorizado en com.nexusdm.bridge. Cópialo y añádelo a allowed_origins o reinstala el puente.`,
    daemon_down:
      "La aplicación está cerrada o el servicio no responde. Abre Nexus Download Manager y vuelve a intentarlo.",
    unknown_error:
      "No se pudo conectar con Nexus Download Manager. Verifica que la app y el puente com.nexusdm.bridge estén instalados.",
  };
  const hint = hints[connection.state] ?? connection.message;
  statusBadge.title = hint;
  connectionMessage.textContent = hint;
  copyIdBtn.hidden = !connection.extensionId;
}

function markDownloadSent(button: HTMLButtonElement): void {
  button.disabled = true;
  button.textContent = "Enviado";
  button.classList.add("sent");
  window.setTimeout(() => {
    button.disabled = false;
    button.textContent = "Descargar";
    button.classList.remove("sent");
  }, 1600);
}

function sendMediaDownload(item: DetectedMedia, button?: HTMLButtonElement): void {
  const pending = webext.runtime.sendMessage({
    type: "download-url",
    url: item.url,
    tabId: item.tabId,
    filename: item.filename,
    isStream: item.isStream,
    manifestUrl: item.manifestUrl,
    referrer: item.referrer,
    headers: item.headers,
  });
  if (!button) {
    void pending.catch(() => {});
    return;
  }
  button.disabled = true;
  void pending
    .then(() => markDownloadSent(button))
    .catch(() => {
      button.disabled = false;
      showToast("No se pudo enviar la descarga.", true);
    });
}

function renderEmptyState(): void {
  const empty = document.createElement("li");
  empty.className = "empty";

  const icon = document.createElement("span");
  icon.className = "empty-icon";
  icon.innerHTML = EMPTY_ICON;

  const title = document.createElement("span");
  title.className = "empty-title";
  title.textContent = "Sin medios detectados";

  const hint = document.createElement("span");
  hint.className = "empty-hint";
  hint.textContent = "Reproduce un video o audio en esta pestaña para verlo aquí.";

  empty.append(icon, title, hint);
  mediaList.append(empty);
}

function renderMedia(items: DetectedMedia[]): void {
  currentMedia = items;
  mediaCount.textContent = String(items.length);
  downloadAllBtn.hidden = items.length <= 1;
  mediaList.replaceChildren();

  if (items.length === 0) {
    renderEmptyState();
    return;
  }

  for (const item of items) {
    const li = document.createElement("li");
    li.className = "media-item";

    const kind = mediaKindInfo(item);
    const icon = document.createElement("span");
    icon.className = `media-icon ${kind.cls}`;
    icon.innerHTML = MEDIA_ICONS[kind.cls] ?? MEDIA_ICONS.video;

    const meta = document.createElement("div");
    meta.className = "media-meta";

    const name = document.createElement("div");
    name.className = "media-name";
    name.textContent = item.filename || item.url;
    name.title = item.url;

    const sub = document.createElement("div");
    sub.className = "media-sub";
    const badge = document.createElement("span");
    badge.className = `type-badge ${kind.cls}`;
    badge.textContent = kind.label;
    sub.append(badge);

    const details = [hostFromUrl(item.url), formatBytes(item.sizeBytes)].filter(Boolean).join(" · ");
    if (details) {
      const span = document.createElement("span");
      span.textContent = details;
      sub.append(span);
    }

    meta.append(name, sub);

    const actions = document.createElement("div");
    actions.className = "media-actions";

    const copyBtn = document.createElement("button");
    copyBtn.type = "button";
    copyBtn.className = "icon-btn";
    copyBtn.title = "Copiar enlace";
    copyBtn.setAttribute("aria-label", `Copiar enlace de ${item.filename || item.url}`);
    copyBtn.innerHTML = COPY_ICON;
    copyBtn.addEventListener("click", () => {
      void copyText(item.url).then((ok) => {
        if (!ok) {
          showToast("No se pudo copiar el enlace.", true);
          return;
        }
        copyBtn.classList.add("copied");
        copyBtn.innerHTML = CHECK_ICON;
        copyBtn.title = "Enlace copiado";
        window.setTimeout(() => {
          copyBtn.classList.remove("copied");
          copyBtn.innerHTML = COPY_ICON;
          copyBtn.title = "Copiar enlace";
        }, 1400);
      });
    });

    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "primary-btn media-download-btn";
    btn.textContent = "Descargar";
    btn.addEventListener("click", () => sendMediaDownload(item, btn));

    actions.append(copyBtn, btn);
    li.append(icon, meta, actions);
    mediaList.append(li);
  }
}

function renderDomainChips(): void {
  excludedDomainsInput.value = excludedDomains.join("\n");
  domainChips.replaceChildren();
  for (const domain of excludedDomains) {
    const li = document.createElement("li");
    li.className = "chip";
    const label = document.createElement("span");
    label.textContent = domain;
    label.title = domain;
    const removeBtn = document.createElement("button");
    removeBtn.type = "button";
    removeBtn.className = "chip-remove";
    removeBtn.setAttribute("aria-label", `Quitar ${domain}`);
    removeBtn.textContent = "×";
    removeBtn.addEventListener("click", () => {
      excludedDomains = excludedDomains.filter((d) => d !== domain);
      renderDomainChips();
    });
    li.append(label, removeBtn);
    domainChips.append(li);
  }
}

function renderState(state: BrowserStateSnapshot): void {
  renderConnection(
    state.connection ?? {
      state: state.connected ? "connected" : "daemon_down",
      message: state.connected ? "Conectado" : "App cerrada",
      extensionId: "",
    },
  );

  toggleIntercept.checked = state.settings.interceptEnabled;
  toggleFloating.checked = state.settings.floatingButtonEnabled;
  minSizeInput.value = String(Math.round(state.settings.minFileSizeBytes / 1024));
  extensionsInput.value = state.settings.interceptExtensions.join(", ");
  excludedDomains = [...state.settings.excludedDomains];
  renderDomainChips();
  renderMedia(state.media);
}

async function init(): Promise<void> {
  const [activeTab] = await webext.tabs.query({ active: true, currentWindow: true });
  activeTabId = activeTab?.id ?? null;

  const state = (await webext.runtime.sendMessage({
    type: "get-state",
    tabId: activeTabId ?? undefined,
  })) as BrowserStateSnapshot;
  renderState(state);
}

copyIdBtn.addEventListener("click", () => {
  const id = currentConnection.extensionId;
  if (!id) return;
  void copyText(id).then((ok) => {
    if (!ok) {
      showToast("No se pudo copiar el ID.", true);
      return;
    }
    copyIdBtn.textContent = "ID copiado";
    window.setTimeout(() => {
      copyIdBtn.textContent = "Copiar ID";
    }, 1800);
  });
});

toggleIntercept.addEventListener("change", () => {
  void webext.runtime.sendMessage({
    type: "update-settings",
    settings: { interceptEnabled: toggleIntercept.checked },
  });
});

toggleFloating.addEventListener("change", () => {
  void webext.runtime.sendMessage({
    type: "update-settings",
    settings: { floatingButtonEnabled: toggleFloating.checked },
  });
});

downloadAllBtn.addEventListener("click", () => {
  if (currentMedia.length === 0) {
    showToast("No hay medios para descargar.", true);
    return;
  }
  for (const item of currentMedia) {
    sendMediaDownload(item);
  }
  mediaList.querySelectorAll<HTMLButtonElement>(".media-download-btn").forEach(markDownloadSent);
  showToast(`Enviados ${currentMedia.length} elementos a Nexus Download Manager.`);
});

clearMediaBtn.addEventListener("click", () => {
  if (typeof activeTabId !== "number") return;
  void webext.runtime.sendMessage({ type: "clear-media", tabId: activeTabId }).then(() => {
    renderMedia([]);
  });
});

domainAddBtn.addEventListener("click", () => {
  const val = domainAddInput.value.trim().toLowerCase().replace(/^https?:\/\//, "").split("/")[0];
  if (!val) return;
  if (!excludedDomains.includes(val)) {
    excludedDomains.push(val);
    renderDomainChips();
  }
  domainAddInput.value = "";
});

domainAddInput.addEventListener("keydown", (event) => {
  if (event.key === "Enter") {
    event.preventDefault();
    domainAddBtn.click();
  }
});

saveSettingsBtn.addEventListener("click", () => {
  const minKb = Math.max(0, Number.parseInt(minSizeInput.value || "0", 10) || 0);
  const interceptExtensions = extensionsInput.value
    .split(",")
    .map((e) => e.trim().toLowerCase().replace(/^\./, ""))
    .filter(Boolean);

  saveSettingsBtn.disabled = true;
  saveSettingsBtn.textContent = "Guardando…";
  void webext.runtime
    .sendMessage({
      type: "update-settings",
      settings: {
        minFileSizeBytes: minKb * 1024,
        interceptExtensions,
        excludedDomains: [...excludedDomains],
      },
    })
    .then(() => {
      saveFeedback.textContent = "Ajustes guardados.";
      showToast("Ajustes guardados.");
      window.setTimeout(() => {
        saveFeedback.textContent = "";
      }, 2000);
    })
    .catch(() => {
      saveFeedback.textContent = "No se pudieron guardar los ajustes.";
      showToast("No se pudieron guardar los ajustes.", true);
    })
    .finally(() => {
      saveSettingsBtn.disabled = false;
      saveSettingsBtn.textContent = "Guardar ajustes";
    });
});

openAppBtn.addEventListener("click", () => {
  void webext.runtime.sendMessage({ type: "ping" }).catch(() => {});
  window.close();
});

void init();

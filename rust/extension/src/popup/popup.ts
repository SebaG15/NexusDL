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

let activeTabId: number | null = null;
let currentMedia: DetectedMedia[] = [];
let excludedDomains: string[] = [];
let currentConnection: ConnectionStatus = {
  state: "unknown_error",
  message: "Comprobando…",
  extensionId: "",
};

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
  connectionMessage.textContent = hints[connection.state] ?? connection.message;
  copyIdBtn.hidden = !connection.extensionId;
}

function sendMediaDownload(item: DetectedMedia): void {
  void webext.runtime.sendMessage({
    type: "download-url",
    url: item.url,
    tabId: item.tabId,
    filename: item.filename,
    isStream: item.isStream,
    manifestUrl: item.manifestUrl,
    referrer: item.referrer,
    headers: item.headers,
  });
}

function renderMedia(items: DetectedMedia[]): void {
  currentMedia = items;
  mediaCount.textContent = String(items.length);
  downloadAllBtn.hidden = items.length <= 1;
  mediaList.replaceChildren();

  if (items.length === 0) {
    const empty = document.createElement("li");
    empty.className = "empty";
    empty.textContent = "Sin medios detectados en esta pestaña.";
    mediaList.append(empty);
    return;
  }

  for (const item of items) {
    const li = document.createElement("li");
    li.className = "media-item";

    const meta = document.createElement("div");
    meta.className = "media-meta";

    const name = document.createElement("div");
    name.className = "media-name";
    name.textContent = item.filename || item.url;
    name.title = item.url;

    const sub = document.createElement("div");
    sub.className = "media-sub";
    const kind = mediaKindInfo(item);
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

    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "primary-btn";
    btn.textContent = "Descargar";
    btn.addEventListener("click", () => sendMediaDownload(item));

    li.append(meta, btn);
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
  const done = (): void => {
    copyIdBtn.textContent = "ID copiado";
    setTimeout(() => {
      copyIdBtn.textContent = "Copiar ID";
    }, 1800);
  };
  if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
    void navigator.clipboard.writeText(id).then(done).catch(done);
  } else {
    done();
  }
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
  for (const item of currentMedia) {
    sendMediaDownload(item);
  }
});

clearMediaBtn.addEventListener("click", () => {
  if (typeof activeTabId !== "number") return;
  void webext.runtime.sendMessage({ type: "clear-media", tabId: activeTabId }).then(() => {
    renderMedia([]);
  });
});

domainAddBtn.addEventListener("click", () => {
  const val = domainAddInput.value.trim().toLowerCase().replace(/^https?:\/\//, "").split("/")[0];
  if (val && !excludedDomains.includes(val)) {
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
      setTimeout(() => {
        saveFeedback.textContent = "";
      }, 2000);
    });
});

openAppBtn.addEventListener("click", () => {
  void webext.runtime.sendMessage({ type: "ping" }).catch(() => {});
  window.close();
});

void init();

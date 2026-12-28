import {
  type BrowserStateSnapshot,
  type ConnectionStatus,
  type DetectedMedia,
  getWebExt,
} from "../shared/protocol.js";

const webext = getWebExt();

const statusBadge = document.getElementById("status-badge") as HTMLElement;
const connectionDetail = document.getElementById("connection-detail") as HTMLElement;
const connectionMessage = document.getElementById("connection-message") as HTMLElement;
const copyIdBtn = document.getElementById("copy-id-btn") as HTMLButtonElement;
const toggleIntercept = document.getElementById("toggle-intercept") as HTMLInputElement;
const toggleFloating = document.getElementById("toggle-floating") as HTMLInputElement;
const mediaCount = document.getElementById("media-count") as HTMLElement;
const mediaList = document.getElementById("media-list") as HTMLUListElement;
const clearMediaBtn = document.getElementById("clear-media") as HTMLButtonElement;
const minSizeInput = document.getElementById("min-size-kb") as HTMLInputElement;
const extensionsInput = document.getElementById("extensions-input") as HTMLTextAreaElement;
const excludedDomainsInput = document.getElementById("excluded-domains-input") as HTMLTextAreaElement;
const saveSettingsBtn = document.getElementById("save-settings") as HTMLButtonElement;
const saveFeedback = document.getElementById("save-feedback") as HTMLElement;

let activeTabId: number | null = null;
let currentConnection: ConnectionStatus = {
  state: "unknown_error",
  message: "Comprobando…",
  extensionId: "",
};

function formatBytes(bytes: number | null): string {
  if (!bytes || bytes <= 0) return "";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function renderConnection(connection: ConnectionStatus): void {
  currentConnection = connection;
  const labels: Record<string, string> = {
    connected: "Conectado",
    host_not_found: "Host no encontrado",
    unauthorized: "ID no autorizado",
    daemon_down: "Daemon no responde",
    unknown_error: "Error de conexión",
  };
  const label = labels[connection.state] ?? "Error de conexión";
  statusBadge.textContent = label;
  statusBadge.className = `badge ${connection.state === "connected" ? "online" : connection.state === "unauthorized" ? "warn" : "offline"}`;

  if (connection.state === "connected") {
    connectionDetail.hidden = true;
    connectionMessage.textContent = "";
    return;
  }

  connectionDetail.hidden = false;
  const hints: Record<string, string> = {
    host_not_found:
      "El manifiesto Native Messaging com.udm.bridge no está registrado en el navegador. Instala o reinstala el host nativo de Ultra Download Manager y vuelve a abrir el navegador.",
    unauthorized:
      `Tu navegador envía el ID ${connection.extensionId || "(desconocido)"}, que no está autorizado en el host nativo com.udm.bridge. Copia el ID y añádelo a allowed_origins del manifiesto del host, o instala el host nativo con la extensión incluida (ID fijo).`,
    daemon_down:
      "El host nativo responde, pero el núcleo de Ultra Download Manager no está disponible. Abre Ultra Download Manager y vuelve a intentarlo.",
    unknown_error:
      "No se pudo contactar con el puente de Ultra Download Manager. Revisa que la extensión y el host nativo com.udm.bridge estén instalados.",
  };
  connectionMessage.textContent = `${connection.message}. ${hints[connection.state] ?? ""}`;
  copyIdBtn.hidden = !connection.extensionId;
}

function renderMedia(items: DetectedMedia[]): void {
  mediaCount.textContent = String(items.length);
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
    const parts = [item.isStream ? "STREAM" : item.mimeType || "MEDIA", formatBytes(item.sizeBytes)].filter(Boolean);
    sub.textContent = parts.join(" · ");

    meta.append(name, sub);

    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "primary-btn";
    btn.textContent = "Descargar";
    btn.addEventListener("click", () => {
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
    });

    li.append(meta, btn);
    mediaList.append(li);
  }
}

function renderState(state: BrowserStateSnapshot): void {
  renderConnection(
    state.connection ?? {
      state: state.connected ? "connected" : "daemon_down",
      message: state.connected ? "Conectado" : "Daemon no responde",
      extensionId: "",
    },
  );

  toggleIntercept.checked = state.settings.interceptEnabled;
  toggleFloating.checked = state.settings.floatingButtonEnabled;
  minSizeInput.value = String(Math.round(state.settings.minFileSizeBytes / 1024));
  extensionsInput.value = state.settings.interceptExtensions.join(", ");
  excludedDomainsInput.value = state.settings.excludedDomains.join("\n");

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

clearMediaBtn.addEventListener("click", () => {
  if (typeof activeTabId !== "number") return;
  void webext.runtime.sendMessage({ type: "clear-media", tabId: activeTabId }).then(() => {
    renderMedia([]);
  });
});

saveSettingsBtn.addEventListener("click", () => {
  const minKb = Math.max(0, Number.parseInt(minSizeInput.value || "0", 10) || 0);
  const interceptExtensions = extensionsInput.value
    .split(",")
    .map((e) => e.trim().toLowerCase().replace(/^\./, ""))
    .filter(Boolean);
  const excludedDomains = excludedDomainsInput.value
    .split(/\r?\n/)
    .map((d) => d.trim().toLowerCase())
    .filter(Boolean);

  void webext.runtime
    .sendMessage({
      type: "update-settings",
      settings: {
        minFileSizeBytes: minKb * 1024,
        interceptExtensions,
        excludedDomains,
      },
    })
    .then(() => {
      saveFeedback.textContent = "Ajustes guardados.";
      setTimeout(() => {
        saveFeedback.textContent = "";
      }, 2000);
    });
});

void init();

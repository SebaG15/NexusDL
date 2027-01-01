import "./styles.css";
import { getBackend, isTauriRuntime, mockBackend, type Backend } from "./api";
import { icon, type IconName } from "./icons";
import {
  basename,
  categoryFromFilename,
  categoryLabel,
  formatBytes,
  formatEta,
  formatSize,
  formatSpeed,
  hostFromUrl,
  isActive,
  kindLabel,
  matchesFilter,
  percent,
  progressRatio,
  statusKind,
  statusLabel,
  totalSpeed,
} from "./format";
import { GiB, manualSparkline, mockConfirm, mockProgressTask, mockTasks, ubuntuSparkline } from "./mock";
import {
  DEFAULT_SETTINGS,
  type AppSettings,
  type Bootstrap,
  type ConfirmItem,
  type ProbeResult,
  type Screen,
  type SettingsTab,
  type SidecarsResponse,
  type Task,
  type ThemePref,
} from "./types";

const backend: Backend = getBackend();
const ROW_H = 58;

interface ConfirmState {
  confirmId: string;
  url: string;
  finalUrl: string;
  filename: string;
  totalBytes: number;
  contentType: string;
  resumable: boolean;
  htmlPage: boolean;
  category: string;
  destDir: string;
  hashAlgo: "none" | "SHA-256" | "BLAKE3" | "MD5";
  hashValue: string;
  loading: boolean;
  kind: string;
}

interface ShutdownState {
  action: "shutdown" | "suspend" | "quit";
  label: string;
  remaining: number;
  total: number;
  timer: number | null;
}

interface UiState {
  boot: Bootstrap;
  settings: AppSettings;
  tasks: Task[];
  connected: boolean;
  filter: string;
  query: string;
  sortColumn: "seq" | "name" | "size" | "progress" | "speed" | "status";
  sortDesc: boolean;
  selectedId: string;
  screen: Screen;
  settingsTab: SettingsTab;
  settingsDraft: AppSettings | null;
  confirm: ConfirmState | null;
  progressTaskId: string | null;
  progressFixture: boolean;
  refreshTaskId: string | null;
  shutdown: ShutdownState | null;
  sidebarOpen: boolean;
  ctxMenu: { x: number; y: number; taskId: string } | null;
  dropActive: boolean;
  sidecars: SidecarsResponse | null;
  clipboardPending: string | null;
  lastTasksEvent: number;
  taskRenderTimer: number | null;
}

type ActionTarget = HTMLElement;

const FILTERS: { key: string; label: string; icon: IconName }[] = [
  { key: "all", label: "Todas", icon: "list" },
  { key: "downloading", label: "Descargando", icon: "download" },
  { key: "queued", label: "En cola", icon: "clock" },
  { key: "completed", label: "Completadas", icon: "checkCircle" },
  { key: "incomplete", label: "Sin terminar", icon: "alert" },
];

const CATEGORIES: { key: string; label: string; icon: IconName; folder: string }[] = [
  { key: "video", label: "Video", icon: "video", folder: "Video" },
  { key: "audio", label: "Música", icon: "audio", folder: "Musica" },
  { key: "documento", label: "Documentos", icon: "document", folder: "Documentos" },
  { key: "comprimido", label: "Comprimidos", icon: "archive", folder: "Comprimidos" },
  { key: "programa", label: "Programas", icon: "program", folder: "Programas" },
  { key: "torrent", label: "Torrents", icon: "magnet", folder: "Torrents" },
];

const CATEGORY_KEYS = ["comprimido", "programa", "documento", "video", "audio", "torrent", "imagen", "otros"];

const LIMIT_OPTIONS: { value: number; label: string }[] = [
  { value: 0, label: "Ilimitado" },
  { value: 512 * 1024, label: "512 KiB/s" },
  { value: 1024 * 1024, label: "1 MiB/s" },
  { value: 2 * 1024 * 1024, label: "2 MiB/s" },
  { value: 5 * 1024 * 1024, label: "5 MiB/s" },
  { value: 10 * 1024 * 1024, label: "10 MiB/s" },
  { value: 25 * 1024 * 1024, label: "25 MiB/s" },
];

const ACCENTS: { key: string; label: string; color: string }[] = [
  { key: "electric", label: "Eléctrico", color: "#2563eb" },
  { key: "cyan", label: "Cian", color: "#00a6e0" },
  { key: "indigo", label: "Índigo", color: "#585be6" },
];

let state: UiState = {
  boot: {
    name: "Nexus Download Manager",
    version: "3.0.0",
    settings: { ...DEFAULT_SETTINGS },
    data_dir: "",
    download_dir: "",
    portable: false,
    disk_free_bytes: 0,
    chromium_extension_id: "",
    firefox_gecko_id: "",
    host_name: "com.ndm.bridge",
    extension_registered: false,
    dark: true,
    effects_active: false,
    low_memory: false,
    platform: "linux",
    version_label: "v3.0.0",
  },
  settings: { ...DEFAULT_SETTINGS },
  tasks: [],
  connected: !backend.demo,
  filter: "all",
  query: "",
  sortColumn: "seq",
  sortDesc: false,
  selectedId: "",
  screen: "main",
  settingsTab: "general",
  settingsDraft: null,
  confirm: null,
  progressTaskId: null,
  progressFixture: false,
  refreshTaskId: null,
  shutdown: null,
  sidebarOpen: false,
  ctxMenu: null,
  dropActive: false,
  sidecars: null,
  clipboardPending: null,
  lastTasksEvent: 0,
  taskRenderTimer: null,
};

let toastTimer: number | null = null;

/* ------------------------------------------------------------------ utils */

function esc(value: unknown): string {
  return String(value ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function byId<T extends HTMLElement = HTMLElement>(id: string): T | null {
  return document.getElementById(id) as T | null;
}

function isMac(): boolean {
  return state.boot.platform === "macos";
}
function shortcut(key: string): string {
  return isMac() ? `⌘${key}` : `Ctrl+${key}`;
}

function isHexColor(value: string): boolean {
  return /^#[0-9a-fA-F]{6}$/.test(value);
}

function hexToRgba(hex: string, alpha: number): string {
  const clean = hex.replace("#", "");
  const r = parseInt(clean.slice(0, 2), 16);
  const g = parseInt(clean.slice(2, 4), 16);
  const b = parseInt(clean.slice(4, 6), 16);
  return `rgba(${r}, ${g}, ${b}, ${alpha})`;
}

function darken(hex: string, amount = 0.14): string {
  const clean = hex.replace("#", "");
  const parts = [0, 2, 4].map((i) => Math.max(0, Math.round(parseInt(clean.slice(i, i + 2), 16) * (1 - amount))));
  return `#${parts.map((n) => n.toString(16).padStart(2, "0")).join("")}`;
}

function setDotted(target: Record<string, unknown>, path: string, value: unknown): void {
  const parts = path.split(".");
  let cursor: Record<string, unknown> = target;
  for (let i = 0; i < parts.length - 1; i += 1) {
    const key = parts[i];
    if (typeof cursor[key] !== "object" || cursor[key] === null) cursor[key] = {};
    cursor = cursor[key] as Record<string, unknown>;
  }
  cursor[parts[parts.length - 1]] = value;
}

function getDotted(target: Record<string, unknown>, path: string): unknown {
  return path.split(".").reduce<unknown>((acc, key) => {
    if (acc && typeof acc === "object") return (acc as Record<string, unknown>)[key];
    return undefined;
  }, target);
}

function toast(message: string, kind: "ok" | "error" | "info" = "info"): void {
  const root = byId("toast-root");
  if (!root) return;
  root.innerHTML = `<div class="toast ${kind}">${icon(kind === "ok" ? "checkCircle" : kind === "error" ? "alert" : "info")}<span>${esc(message)}</span></div>`;
  if (toastTimer !== null) window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => {
    if (root) root.innerHTML = "";
    toastTimer = null;
  }, 2600);
}

/* ------------------------------------------------------------- preferences */

function effectiveTheme(): "dark" | "light" {
  if (state.settings.theme === "system") return state.boot.dark ? "dark" : "light";
  return state.settings.theme;
}

function applyDocumentPrefs(): void {
  const html = document.documentElement;
  html.dataset.theme = effectiveTheme();
  html.dataset.tauri = isTauriRuntime ? "1" : "0";
  html.dataset.effects = state.boot.effects_active ? "translucent" : "opaque";
  html.dataset.motion = state.settings.visual_effects === "light" ? "reduced" : "full";
  const accent = state.settings.accent || "electric";
  if (isHexColor(accent)) {
    html.dataset.accent = "custom";
    html.style.setProperty("--accent", accent);
    html.style.setProperty("--accent-hover", darken(accent));
    html.style.setProperty("--accent-soft", hexToRgba(accent, 0.18));
    html.style.setProperty("--accent-border", hexToRgba(accent, 0.45));
  } else {
    html.dataset.accent = accent;
    html.style.removeProperty("--accent");
    html.style.removeProperty("--accent-hover");
    html.style.removeProperty("--accent-soft");
    html.style.removeProperty("--accent-border");
  }
}

function accentColor(): string {
  const accent = state.settings.accent;
  if (isHexColor(accent)) return accent;
  return ACCENTS.find((item) => item.key === accent)?.color || "#2563eb";
}

/* -------------------------------------------------------------- task logic */

function visibleTasks(): Task[] {
  const query = state.query.trim().toLowerCase();
  const list = state.tasks.filter((task) => {
    if (!matchesFilter(task, state.filter)) return false;
    if (!query) return true;
    return (
      task.filename.toLowerCase().includes(query) ||
      task.url.toLowerCase().includes(query) ||
      (task.dest_dir || "").toLowerCase().includes(query)
    );
  });
  if (state.sortColumn !== "seq") {
    const column = state.sortColumn;
    list.sort((a, b) => {
      let diff = 0;
      switch (column) {
        case "name":
          diff = a.filename.toLowerCase().localeCompare(b.filename.toLowerCase());
          break;
        case "size":
          diff = a.total_bytes - b.total_bytes;
          break;
        case "progress":
          diff = progressRatio(a) - progressRatio(b);
          break;
        case "speed":
          diff = (a.speed_bps || 0) - (b.speed_bps || 0);
          break;
        case "status":
          diff = statusLabel(a.status).localeCompare(statusLabel(b.status));
          break;
        default:
          diff = 0;
      }
      return state.sortDesc ? -diff : diff;
    });
  }
  return list;
}

function selectedTask(): Task | null {
  return state.tasks.find((task) => task.id === state.selectedId) || null;
}

function progressTask(): Task | null {
  if (state.progressFixture) return state.boot.download_dir ? mockProgressTask() : state.tasks.find(isActive) || mockProgressTask();
  if (!state.progressTaskId) return null;
  const found = state.tasks.find((task) => task.id === state.progressTaskId);
  if (found) return found;
  if (backend.demo) return mockProgressTask();
  return null;
}

function refreshTaskData(): { filename: string; url: string; downloaded: number } {
  if (state.refreshTaskId && state.refreshTaskId !== "__fixture") {
    const task = state.tasks.find((item) => item.id === state.refreshTaskId);
    if (task) return { filename: task.filename, url: task.url, downloaded: task.downloaded_bytes };
  }
  return { filename: "archivo-expirado.zip", url: "https://example.com/archivo-expirado.zip", downloaded: Math.round(1.2 * GiB) };
}

function countForFilter(key: string): number {
  return state.tasks.filter((task) => matchesFilter(task, key)).length;
}

function filterTitle(): string {
  if (state.filter === "all") return "Todas las descargas";
  if (state.filter === "downloading") return "Descargando";
  if (state.filter === "queued") return "En cola";
  if (state.filter === "completed") return "Completadas";
  if (state.filter === "incomplete") return "Sin terminar";
  return categoryLabel(state.filter);
}

function taskIconName(task: Pick<Task, "category" | "filename">): IconName {
  switch (task.category) {
    case "video":
      return "video";
    case "audio":
      return "audio";
    case "documento":
      return "document";
    case "comprimido":
      return "archive";
    case "programa":
      return "program";
    case "torrent":
      return "magnet";
    case "imagen":
      return "download";
    default:
      return "document";
  }
}

function badgeHtml(status: string): string {
  return `<span class="badge ${statusKind(status)}"><span class="dot"></span><span>${esc(statusLabel(status))}</span></span>`;
}

function barClass(status: string): string {
  const kind = statusKind(status);
  if (kind === "completed") return "ok";
  if (kind === "paused") return "warn";
  if (kind === "error") return "error";
  if (kind === "queued" || kind === "cancelled") return "idle";
  return "";
}

function samplesFor(task: Task): number[] {
  if (task.status === "downloading") {
    return task.id === "t-manual" ? manualSparkline : ubuntuSparkline;
  }
  const flat = new Array<number>(32).fill(Math.max(0, task.speed_bps || 0));
  return flat;
}

function sparklineSvg(samples: number[], width = 292, height = 62): string {
  const max = Math.max(1, ...samples);
  const step = width / Math.max(1, samples.length - 1);
  const points = samples.map((value, index) => {
    const x = index * step;
    const y = height - 6 - (Math.max(0, value) / max) * (height - 16);
    return [x, y] as const;
  });
  if (points.length === 0) return "";
  const line = points.map(([x, y], index) => `${index === 0 ? "M" : "L"}${x.toFixed(1)} ${y.toFixed(1)}`).join(" ");
  const area = `${line} L${width} ${height} L0 ${height} Z`;
  const grid = [0.33, 0.66].map((ratio) => `<line class="grid" x1="0" y1="${(height * ratio).toFixed(1)}" x2="${width}" y2="${(height * ratio).toFixed(1)}"/>`).join("");
  return `<svg class="sparkline" viewBox="0 0 ${width} ${height}" preserveAspectRatio="none" role="img" aria-label="Gráfico de velocidad en vivo">${grid}<path class="area" d="${area}"/><path class="line" d="${line}"/></svg>`;
}

/* -------------------------------------------------------------- shell view */

function renderShell(): void {
  const app = byId("app");
  if (!app) return;
  const appShell = app.querySelector(".app-shell");
  const existingOverlay = byId("overlay-root");
  const existingToasts = byId("toast-root");
  const html = `
    <div class="app-shell" data-tauri-drag-region>
      <div class="titlebar">
        <div class="titlebar-drag" data-tauri-drag-region>
          <img src="./icon.svg" alt="" />
          <span>Nexus Download Manager</span>
        </div>
        <button class="titlebar-btn" data-action="window-minimize" aria-label="Minimizar" title="Minimizar">${icon("minimize", 14)}</button>
        <button class="titlebar-btn" data-action="window-maximize" aria-label="Maximizar" title="Maximizar">${icon("maximize", 13)}</button>
        <button class="titlebar-btn close" data-action="window-close" aria-label="Cerrar" title="Cerrar">${icon("close", 14)}</button>
      </div>
      <header class="toolbar" id="toolbar">${toolbarHtml()}</header>
      <div class="workspace" id="workspace">
        <aside class="sidebar" id="sidebar" aria-label="Navegación">${sidebarHtml()}</aside>
        <button class="sidebar-scrim" data-action="toggle-sidebar" aria-label="Cerrar barra lateral" tabindex="-1"></button>
        <main class="main-col">
          <div id="list-region"></div>
        </main>
        <aside class="inspector" id="inspector" aria-label="Inspector de descarga"></aside>
        <div class="drop-overlay hidden" id="drop-overlay">${icon("download", 26)}Suelta para descargar<span>URLs, enlaces magnet o archivos .torrent</span></div>
      </div>
      <footer class="statusbar" id="statusbar"></footer>
    </div>
    <div id="overlay-root"></div>
    <div id="toast-root" class="toast-region"></div>`;
  app.innerHTML = html;
  void existingOverlay;
  void existingToasts;
  refreshSidebar();
  renderListRegion();
  refreshInspector();
  refreshStatusbar();
  refreshConnection();
  applyDocumentPrefs();
  renderOverlay();
}

function toolbarHtml(): string {
  const selected = selectedTask();
  const anyActive = state.tasks.some(isActive);
  const anyPaused = state.tasks.some((task) => task.status === "paused");
  const anyCompleted = state.tasks.some((task) => task.status === "completed");
  const pauseEnabled = selected ? isActive(selected) || selected.status === "queued" : anyActive;
  const resumeEnabled = selected ? selected.status === "paused" || selected.status === "failed" || selected.status === "queued" || selected.status === "expired_link" : anyPaused;
  return `
    <button class="btn btn-ghost btn-icon" data-action="toggle-sidebar" title="Alternar barra lateral" aria-label="Alternar barra lateral">${icon("sidebar", 17)}</button>
    <button class="btn btn-primary" data-action="open-add" title="Añadir URL (${shortcut("N")})">${icon("plus", 16)}<span class="btn-label">Añadir URL</span><kbd>${isMac() ? "⌘N" : "Ctrl+N"}</kbd></button>
    <span class="toolbar-sep"></span>
    <button class="btn btn-tool btn-ghost" data-action="pause-selected" title="Pausar" ${pauseEnabled ? "" : "disabled"}>${icon("pause")}<span class="btn-label">Pausar</span></button>
    <button class="btn btn-tool btn-ghost" data-action="resume-selected" title="Reanudar" ${resumeEnabled ? "" : "disabled"}>${icon("play")}<span class="btn-label">Reanudar</span></button>
    <button class="btn btn-tool btn-ghost btn-ghost-danger" data-action="remove-selected" title="Eliminar" ${selected ? "" : "disabled"}>${icon("trash")}<span class="btn-label">Eliminar</span></button>
    <button class="btn btn-tool btn-ghost" data-action="clear-completed" title="Limpiar completadas" ${anyCompleted ? "" : "disabled"}>${icon("clean")}<span class="btn-label">Limpiar</span></button>
    <label class="search">${icon("search", 15)}<input id="search-input" type="search" placeholder="Buscar..." aria-label="Buscar descargas" autocomplete="off" spellcheck="false" value="${esc(state.query)}" /><kbd>${isMac() ? "⌘F" : "Ctrl+F"}</kbd></label>
    <span class="toolbar-spacer"></span>
    <span class="conn ${state.connected ? "" : "offline"}" id="conn-chip" title="${state.connected ? "Servicio de descargas conectado" : "Sin conexión con el servicio"}"><span class="dot"></span><span class="conn-label">${state.connected ? "Conectado" : "Sin conexión"}</span></span>
    <button class="btn btn-tool btn-ghost btn-settings" data-action="open-settings" title="Opciones (${shortcut(",")})">${icon("options", 16)}<span class="btn-label">Opciones</span></button>`;
}

function sidebarHtml(): string {
  const statusItems = FILTERS.map((filter) => {
    const active = state.filter === filter.key;
    return `<button class="side-item ${active ? "active" : ""}" data-action="set-filter" data-filter="${filter.key}" data-kind="${filter.key}" aria-pressed="${active}">${icon(filter.icon)}<span>${filter.label}</span><span class="count">${countForFilter(filter.key)}</span></button>`;
  }).join("");
  const categoryItems = CATEGORIES.map((category) => {
    const active = state.filter === category.key;
    return `<button class="side-item ${active ? "active" : ""}" data-action="set-filter" data-filter="${category.key}" data-kind="${category.key}" aria-pressed="${active}">${icon(category.icon)}<span>${category.label}</span><span class="count">${countForFilter(category.key)}</span></button>`;
  }).join("");
  return `
    <div class="brand">
      <img src="./icon.svg" alt="" />
      <div class="brand-copy">
        <span class="brand-name">Nexus Download Manager</span>
        <span class="brand-version">${esc(state.boot.version_label || "v3.0.0")}</span>
      </div>
    </div>
    <nav class="side-section" aria-label="Estado">
      <span class="side-label">Estado</span>
      ${statusItems}
    </nav>
    <nav class="side-section" aria-label="Categorías">
      <span class="side-label">Categorías</span>
      ${categoryItems}
    </nav>
    <div class="sidebar-spacer"></div>
    <div class="storage-card" title="${esc(state.boot.download_dir)}">
      <div class="storage-top"><span>Libre</span><span>${esc(formatBytes(state.boot.disk_free_bytes))}</span></div>
      <div class="storage-bar" aria-hidden="true"><i style="--used: 0.18"></i></div>
      <span class="storage-path">${esc(state.boot.download_dir || state.settings.default_dir || "")}</span>
    </div>`;
}

function refreshSidebar(): void {
  const sidebar = byId("sidebar");
  if (sidebar) sidebar.innerHTML = sidebarHtml();
}

function refreshConnection(): void {
  const chip = byId("conn-chip");
  if (!chip) return;
  chip.className = `conn ${state.connected ? "" : "offline"}`;
  chip.innerHTML = `<span class="dot"></span><span class="conn-label">${state.connected ? "Conectado" : "Sin conexión"}</span>`;
}

function renderListRegion(): void {
  const region = byId("list-region");
  if (!region) return;
  const tasks = visibleTasks();
  const has = tasks.length > 0;
  const workspace = byId("workspace");
  if (workspace) {
    workspace.classList.toggle("no-inspector", !selectedTask());
    workspace.classList.toggle("sidebar-open", state.sidebarOpen);
  }
  const arrow = (column: string) =>
    state.sortColumn === column ? `<span class="sort">${state.sortDesc ? "▼" : "▲"}</span>` : "";
  const head = `<div class="table-head" role="row">
      <button class="th col-name" data-action="sort" data-col="name">Nombre ${arrow("name")}</button>
      <button class="th th-right col-size" data-action="sort" data-col="size">Tamaño ${arrow("size")}</button>
      <button class="th col-progress" data-action="sort" data-col="progress">Progreso ${arrow("progress")}</button>
      <button class="th th-right col-speed" data-action="sort" data-col="speed">Velocidad ${arrow("speed")}</button>
      <span class="th col-eta">Restante</span>
      <button class="th col-status" data-action="sort" data-col="status">Estado ${arrow("status")}</button>
    </div>`;
  region.innerHTML = `
    <div class="ctx-row">
      <div class="ctx-title"><strong>${esc(filterTitle())}</strong><span class="mono">(${tasks.length} ${tasks.length === 1 ? "tarea" : "tareas"})</span></div>
      <span class="ctx-hint">${has ? "Haz clic en una fila para inspeccionar segmentos" : ""}</span>
    </div>
    ${
      has
        ? `${head}<div class="list-scroll" id="list-scroll" role="list"><div class="list-inner" id="list-inner" style="height:${tasks.length * ROW_H}px"></div></div>`
        : emptyHtml()
    }`;
  renderRowsWindow();
}

function emptyHtml(): string {
  const filtered = state.query.trim() !== "" || state.filter !== "all";
  return `<div class="empty">
    <div class="empty-icon">${icon(filtered ? "search" : "download", 28)}</div>
    <h2>${filtered ? "Sin resultados" : "Sin descargas todavía"}</h2>
    <p>${filtered ? "No hay descargas que coincidan con este filtro o búsqueda." : "Añade una URL, enlace magnet o inicia una descarga desde tu navegador."}</p>
    <div class="empty-actions">
      <button class="btn btn-primary" data-action="open-add">${icon("plus")}Añadir URL</button>
      <button class="btn btn-secondary" data-action="open-settings">${icon("options")}Opciones</button>
    </div>
  </div>`;
}

function rowHtml(task: Task, index: number): string {
  const pct = percent(task.downloaded_bytes, task.total_bytes);
  const ratio = progressRatio(task);
  const kind = statusKind(task.status);
  const selected = task.id === state.selectedId;
  const subtitle = task.error
    ? task.error
    : `${kindLabel(task)} · ${hostFromUrl(task.url)}`;
  const paused = task.status === "paused";
  const canPause = isActive(task) || task.status === "queued";
  return `<div class="row ${selected ? "selected" : ""}" role="listitem" tabindex="0" data-id="${esc(task.id)}" data-action="select-task" data-index="${index}" style="transform: translateY(${index * ROW_H}px)">
    <div class="row-name">
      <span class="task-icon cat-${esc(task.category)}">${icon(taskIconName(task), 16)}</span>
      <span class="name-text">
        <span class="title">${esc(task.filename)}</span>
        <span class="sub ${task.error ? "error" : ""}">${esc(subtitle)}</span>
      </span>
      <span class="row-actions">
        ${
          canPause
            ? `<button class="mini-btn" data-action="row-pause" data-id="${esc(task.id)}" title="Pausar" aria-label="Pausar ${esc(task.filename)}">${icon("pause", 15)}</button>`
            : `<button class="mini-btn" data-action="row-resume" data-id="${esc(task.id)}" title="${paused ? "Reanudar" : "Reintentar"}" aria-label="Reanudar ${esc(task.filename)}">${icon("play", 15)}</button>`
        }
        <button class="mini-btn" data-action="row-folder" data-id="${esc(task.id)}" title="Abrir carpeta" aria-label="Abrir carpeta de ${esc(task.filename)}">${icon("folderOpen", 15)}</button>
        <button class="mini-btn" data-action="row-progress" data-id="${esc(task.id)}" title="Ver detalles" aria-label="Ver detalles de ${esc(task.filename)}">${icon("external", 15)}</button>
      </span>
    </div>
    <span class="cell-size col-size mono">${esc(formatSize(task.total_bytes))}</span>
    <div class="cell-cell col-progress">
      <div class="bar ${barClass(task.status)}" role="progressbar" aria-valuenow="${pct}" aria-valuemin="0" aria-valuemax="100" aria-label="Progreso de ${esc(task.filename)}"><i style="--p: ${ratio.toFixed(4)}"></i></div>
      <span class="cell-pct">${pct}%</span>
    </div>
    <span class="cell-speed col-speed mono">${task.status === "downloading" ? esc(formatSpeed(task.speed_bps)) : "--"}</span>
    <span class="cell-eta col-eta mono">${isActive(task) || task.status === "paused" ? esc(formatEta(task.eta_secs)) : "--"}</span>
    <span class="col-status">${badgeHtml(task.status)}</span>
  </div>`;
}

function renderRowsWindow(): void {
  const scroller = byId<HTMLDivElement>("list-scroll");
  const inner = byId<HTMLDivElement>("list-inner");
  if (!scroller || !inner) return;
  const tasks = visibleTasks();
  if (tasks.length === 0) {
    inner.innerHTML = "";
    return;
  }
  const viewport = scroller.clientHeight || window.innerHeight - 200;
  const start = Math.max(0, Math.floor(scroller.scrollTop / ROW_H) - 5);
  const end = Math.min(tasks.length, Math.ceil((scroller.scrollTop + viewport) / ROW_H) + 5);
  const rows: string[] = [];
  for (let i = start; i < end; i += 1) rows.push(rowHtml(tasks[i], i));
  inner.innerHTML = rows.join("");
}

function refreshInspector(): void {
  const inspector = byId("inspector");
  if (!inspector) return;
  const task = selectedTask();
  if (!task) {
    inspector.innerHTML = `<div class="inspector-head"><span>Inspector en vivo</span></div><p class="hint">Selecciona una descarga para ver su velocidad, segmentos y acciones.</p>`;
    return;
  }
  const pct = percent(task.downloaded_bytes, task.total_bytes);
  const segments = task.segments && task.segments.length > 0 ? task.segments : Array.from({ length: 8 }, () => ({ start: 0, end: 1, downloaded: 0 }));
  const segmentsHtml = segments
    .slice(0, 8)
    .map((segment) => {
      const total = Math.max(1, segment.end - segment.start);
      const ratio = Math.min(1, Math.max(0, segment.downloaded / total));
      return `<i style="--p: ${ratio.toFixed(3)}"></i>`;
    })
    .join("");
  const activeConns = task.active_connections || 0;
  const resumable = task.status === "paused" || activeConns > 0 || (task.downloaded_bytes > 0 && task.status !== "completed");
  const accent = state.settings.accent;
  const swatches = ACCENTS.map(
    (item) =>
      `<button class="swatch-dot ${accent === item.key ? "on" : ""}" data-action="accent-set" data-value="${item.key}" style="background:${item.color}" title="${item.label}" aria-label="${item.label}"></button>`,
  ).join("");
  const isPausedOrStopped = !isActive(task);
  inspector.innerHTML = `
    <div class="inspector-head"><span>Inspector en vivo</span><button class="mini-btn" data-action="close-inspector" title="Ocultar inspector" aria-label="Ocultar inspector">${icon("chevronDown", 14)}</button></div>
    <div class="insp-task">
      <div class="insp-task-top">
        <span class="task-icon cat-${esc(task.category)}">${icon(taskIconName(task), 16)}</span>
        <span class="insp-task-name">${esc(task.filename)}</span>
      </div>
      <div>${badgeHtml(task.status)}</div>
    </div>
    <div class="insp-card">
      <div class="insp-speed"><span class="insp-card-label">Velocidad en vivo</span><strong>${task.status === "downloading" ? esc(formatSpeed(task.speed_bps)) : "--"}</strong></div>
      ${sparklineSvg(samplesFor(task))}
    </div>
    <div class="insp-stats">
      <div class="stat"><span>Descargado</span><strong>${esc(formatBytes(task.downloaded_bytes))} / ${esc(formatSize(task.total_bytes))}</strong></div>
      <div class="stat"><span>Restante</span><strong>${esc(formatEta(task.eta_secs))}</strong></div>
      <div class="stat"><span>Progreso</span><strong>${pct}%</strong></div>
      <div class="stat"><span>Reanudación</span><strong>${resumable ? "Sí" : "No"}</strong></div>
    </div>
    <div class="insp-card">
      <div class="insp-speed"><span class="insp-card-label">Segmentos</span><span class="mono muted" style="font-size:11px">${activeConns > 0 ? `${activeConns} activos` : `${segments.length} segmentos`}</span></div>
      <div class="insp-segments" aria-hidden="true">${segmentsHtml}</div>
    </div>
    <div class="insp-card">
      <span class="insp-card-label">Acento azul</span>
      <div class="swatches">
        ${swatches}
        <label class="swatch-custom" title="Color personalizado">
          <input type="color" data-action="accent-custom" value="${accentColor()}" aria-label="Elegir color personalizado" />
          ${icon("palette", 13)}
        </label>
      </div>
    </div>
    <div class="insp-actions">
      <button class="btn" data-action="row-progress" data-id="${esc(task.id)}">${icon("external")}Ver detalles</button>
      <button class="btn" data-action="copy-url" data-url="${esc(task.url)}">${icon("copy")}Copiar URL</button>
      ${
        isPausedOrStopped
          ? `<button class="btn" data-action="row-resume" data-id="${esc(task.id)}">${icon("play")}${task.status === "paused" ? "Reanudar" : "Reintentar"}</button>`
          : `<button class="btn" data-action="row-pause" data-id="${esc(task.id)}">${icon("pause")}Pausar</button>`
      }
      <button class="btn" data-action="row-folder" data-id="${esc(task.id)}">${icon("folderOpen")}Abrir carpeta</button>
      <button class="btn" data-action="open-refresh" data-id="${esc(task.id)}">${icon("refresh")}Refrescar enlace</button>
      <button class="btn btn-ghost-danger" data-action="row-remove" data-id="${esc(task.id)}">${icon("trash")}Eliminar</button>
    </div>`;
}

function refreshStatusbar(): void {
  const bar = byId("statusbar");
  if (!bar) return;
  const activeCount = state.tasks.filter(isActive).length;
  const queuedCount = state.tasks.filter((task) => task.status === "queued" || task.status === "paused").length;
  const speed = totalSpeed(state.tasks);
  const limit = state.settings.global_speed_limit_bps || 0;
  const limitOptions = LIMIT_OPTIONS.map(
    (option) => `<option value="${option.value}" ${option.value === limit ? "selected" : ""}>${option.label}</option>`,
  ).join("");
  const extOk = state.boot.extension_registered;
  bar.innerHTML = `
    <span class="status-left" title="Activas: ${activeCount} · En cola: ${queuedCount} · ${esc(speed > 0 ? formatSpeed(speed) : "0 B/s")}">Activas: ${activeCount} &nbsp;·&nbsp; En cola: ${queuedCount} &nbsp;·&nbsp; ${esc(speed > 0 ? formatSpeed(speed) : "0 B/s")}</span>
    <span class="status-right">
      <span class="status-label">Límite:</span>
      <select class="status-select" id="limit-select" aria-label="Límite de velocidad">${limitOptions}</select>
      <span class="status-divider"></span>
      <button class="status-ext ${extOk ? "" : "off"}" data-action="open-browser-settings" title="Abrir ajustes de navegador"><span class="status-ext-prefix">Extensión: </span>${extOk ? "Conectada" : "No registrada"}</button>
    </span>`;
}

function refreshListRegion(): void {
  renderListRegion();
}

function refreshSelectedState(): void {
  const toolbar = byId("toolbar");
  if (toolbar) toolbar.innerHTML = toolbarHtml();
  refreshSidebar();
  refreshListRegion();
  refreshInspector();
  refreshStatusbar();
}

/* ------------------------------------------------------------ modal views */

function renderOverlay(): void {
  const root = byId("overlay-root");
  if (!root) return;
  switch (state.screen) {
    case "confirm":
      root.innerHTML = state.confirm ? confirmHtml(state.confirm) : "";
      break;
    case "progress":
      root.innerHTML = progressHtml();
      break;
    case "settings":
      root.innerHTML = state.settingsDraft ? settingsHtml(state.settingsDraft) : "";
      break;
    case "refresh":
      root.innerHTML = refreshHtml();
      break;
    case "shutdown":
      root.innerHTML = state.shutdown ? shutdownHtml(state.shutdown) : "";
      break;
    default:
      root.innerHTML = "";
  }
}

function closeModal(): void {
  if (state.screen === "shutdown" && state.shutdown?.timer) {
    window.clearInterval(state.shutdown.timer);
    state.shutdown.timer = null;
  }
  state.screen = "main";
  state.confirm = null;
  state.progressTaskId = null;
  state.progressFixture = false;
  state.refreshTaskId = null;
  state.shutdown = null;
  state.settingsDraft = null;
  renderOverlay();
  refreshSelectedState();
}

function summaryConfirm(confirm: ConfirmState): string {
  const parts = [`Tipo: ${confirm.kind || "Archivo"}`];
  if (confirm.totalBytes > 0) parts.push(`Tamaño: ${formatBytes(confirm.totalBytes)}`);
  if (confirm.filename) parts.push(`Reanudable: ${confirm.resumable ? "Sí" : "No"}`);
  return parts.join(" · ");
}

function confirmHtml(confirm: ConfirmState): string {
  const categories = CATEGORY_KEYS.map(
    (key) => `<option value="${key}" ${confirm.category === key ? "selected" : ""}>${categoryLabel(key)}</option>`,
  ).join("");
  const algorithms = ["none", "SHA-256", "BLAKE3", "MD5"]
    .map((algo) => `<option value="${algo}" ${confirm.hashAlgo === algo ? "selected" : ""}>${algo === "none" ? "Sin verificación" : algo}</option>`)
    .join("");
  return `<div class="modal-backdrop" data-action="backdrop">
    <section class="modal narrow" role="dialog" aria-modal="true" aria-labelledby="confirm-title">
      <header class="modal-head">
        <div class="modal-icon">${icon(taskIconName({ category: confirm.category, filename: confirm.filename }), 20)}</div>
        <div class="modal-head-copy">
          <h2 id="confirm-title">Nueva descarga</h2>
          <p>${esc(summaryConfirm(confirm))}</p>
        </div>
        <button class="btn btn-ghost btn-icon modal-close" data-action="close-modal" aria-label="Cerrar diálogo" title="Cerrar">${icon("close")}</button>
      </header>
      <div class="modal-body">
        ${
          confirm.htmlPage
            ? `<div class="notice warning" role="alert">${icon("alert")}<div><strong>Esta URL es una página web, no un archivo directo</strong> (por ejemplo MediaFire). Abre la página, inicia la descarga desde la extensión o pega aquí el enlace final del archivo.</div></div>`
            : ""
        }
        ${confirm.loading ? `<div class="notice info">${icon("refresh")}<div>Analizando enlace y tamaño del archivo…</div></div>` : ""}
        <div class="field">
          <label for="confirm-url">URL</label>
          <input id="confirm-url" class="input mono-input" data-confirm-field="url" value="${esc(confirm.url)}" placeholder="https://…, magnet:?… o ruta .torrent" spellcheck="false" autocomplete="off" />
        </div>
        <div class="form-grid">
          <div class="field">
            <label for="confirm-name">Guardar como</label>
            <input id="confirm-name" class="input" data-confirm-field="filename" value="${esc(confirm.filename)}" placeholder="nombre-del-archivo.ext" spellcheck="false" autocomplete="off" />
          </div>
          <div class="field">
            <label for="confirm-cat">Categoría</label>
            <select id="confirm-cat" class="select" data-confirm-field="category">${categories}</select>
          </div>
        </div>
        <div class="field">
          <label for="confirm-dir">Carpeta</label>
          <div class="input-row">
            <input id="confirm-dir" class="input mono-input" data-confirm-field="destDir" value="${esc(confirm.destDir)}" placeholder="Carpeta de destino" spellcheck="false" autocomplete="off" />
            <button class="btn btn-secondary" data-action="confirm-browse">${icon("folderOpen")}Examinar…</button>
          </div>
        </div>
        <details class="advanced" id="confirm-advanced">
          <summary>${icon("options")}Opciones avanzadas<span class="chev">${icon("chevronDown")}</span></summary>
          <div class="advanced-body">
            <div class="form-grid">
              <div class="field">
                <label for="confirm-hash-algo">Verificación de integridad</label>
                <select id="confirm-hash-algo" class="select" data-confirm-field="hashAlgo">${algorithms}</select>
              </div>
              <div class="field">
                <label for="confirm-hash-value">Valor del hash (opcional)</label>
                <input id="confirm-hash-value" class="input mono-input" data-confirm-field="hashValue" value="${esc(confirm.hashValue)}" placeholder="Hash SHA-256, BLAKE3 o MD5" spellcheck="false" autocomplete="off" ${confirm.hashAlgo === "none" ? "disabled" : ""} />
              </div>
            </div>
            <p class="hint">El hash se verifica al completar la descarga. Se admiten SHA-256, BLAKE3 y MD5 (legado).</p>
          </div>
        </details>
      </div>
      <footer class="modal-foot">
        <button class="btn btn-ghost" data-action="close-modal">Cancelar</button>
        <span class="spacer"></span>
        <button class="btn btn-secondary" data-action="confirm-later" ${!confirm.url.trim() ? "disabled" : ""}>${icon("clock")}Descargar después</button>
        <button class="btn btn-primary" data-action="confirm-start" ${!confirm.url.trim() || confirm.loading ? "disabled" : ""}>${icon("download")}Iniciar descarga</button>
      </footer>
    </section>
  </div>`;
}

function progressSegments(task: Task): { index: number; downloaded: number; total: number; ratio: number; speed: number }[] {
  const segments = task.segments && task.segments.length > 0 ? task.segments : [];
  if (segments.length > 0) {
    return segments.slice(0, 8).map((segment, index) => {
      const total = Math.max(1, segment.end - segment.start);
      const downloaded = Math.min(total, Math.max(0, segment.downloaded));
      return { index: index + 1, downloaded, total, ratio: downloaded / total, speed: segment.speed_bps || 0 };
    });
  }
  // No segment information yet: derive 8 equal blocks from the global progress.
  const blocks = 8;
  const blockSize = Math.max(1, Math.round(task.total_bytes / blocks));
  return Array.from({ length: blocks }, (_, index) => {
    const downloaded = Math.max(0, Math.min(blockSize, task.downloaded_bytes - index * blockSize));
    return { index: index + 1, downloaded, total: blockSize, ratio: downloaded / blockSize, speed: 0 };
  });
}

function progressHtml(): string {
  const task = progressTask();
  if (!task) return "";
  const segments = progressSegments(task);
  const pct = percent(task.downloaded_bytes, task.total_bytes);
  const connections = Math.max(segments.length, task.active_connections || segments.length);
  const activeSegments = segments.filter((segment) => segment.ratio > 0 && segment.ratio < 1).length;
  const activeLabel = Math.max(1, activeSegments, task.status === "downloading" ? task.active_connections || 0 : 0);
  const barBlocks = Array.from({ length: 8 }, (_, index) => {
    const segment = segments[index % Math.max(1, segments.length)];
    const ratio = segments[index] ? segment.ratio : 0;
    const cls = ratio >= 1 ? "done" : ratio > 0 ? "active" : "";
    return `<i class="${cls}" style="--p: ${ratio.toFixed(3)}"></i>`;
  }).join("");
  const rows = segments
    .map((segment) => {
      const done = segment.ratio >= 1;
      const stateLabel = done ? "Completado" : segment.ratio > 0 ? "Recibiendo" : "Pendiente";
      const cls = done ? "done" : segment.ratio > 0 ? "" : "idle";
      return `<tr>
        <td class="mono">#${segment.index}</td>
        <td class="mono">${esc(formatBytes(segment.downloaded))}</td>
        <td><span class="seg-state ${cls}"><i></i>${stateLabel}</span></td>
        <td class="mono">${segment.speed > 0 ? esc(formatSpeed(segment.speed)) : "--"}</td>
      </tr>`;
    })
    .join("");
  const speedText = task.status === "downloading" && task.speed_bps > 0 ? formatSpeed(task.speed_bps) : "--";
  const paused = task.status === "paused" || task.status === "completed" || task.status === "cancelled";
  const samples = samplesFor(task);
  return `<div class="modal-backdrop" data-action="backdrop">
    <section class="modal progress-modal" role="dialog" aria-modal="true" aria-labelledby="progress-title">
      <header class="modal-head">
        <div class="modal-icon">${icon(taskIconName(task), 20)}</div>
        <div class="modal-head-copy">
          <div class="progress-head-name"><h2 id="progress-title">${esc(task.filename)}</h2></div>
          <div>${badgeHtml(task.status)}</div>
        </div>
        <button class="btn btn-ghost btn-icon modal-close" data-action="close-modal" aria-label="Cerrar diálogo" title="Cerrar">${icon("close")}</button>
      </header>
      <div class="modal-body">
        <div class="field">
          <span class="field-label">URL</span>
          <div class="url-row">
            <div class="url-box" title="${esc(task.url)}">${esc(task.url)}</div>
            <button class="btn btn-secondary btn-sm" data-action="copy-url" data-url="${esc(task.url)}">${icon("copy", 14)}Copiar</button>
          </div>
        </div>
        <div class="progress-cols">
        <div class="progress-left">
        <div class="speed-panel">
          <div class="speed-panel-head">
            <div><div class="label">Velocidad en vivo</div><div class="metric-xl">${esc(speedText)}</div></div>
            <div class="legend"><span><i class="active"></i>${activeLabel} ${activeLabel === 1 ? "conexión activa" : "conexiones activas"}</span></div>
          </div>
          ${sparklineSvg(samples, 520, 78)}
        </div>
        <div class="progress-track">
          <div class="conn-bar" role="progressbar" aria-valuenow="${pct}" aria-valuemin="0" aria-valuemax="100" aria-label="Progreso por conexiones simultáneas">${barBlocks}</div>
          <div class="legend">
            <span><i class="done"></i>Completado</span>
            <span><i class="active"></i>Conexión activa (${connections})</span>
            <span><i></i>Pendiente</span>
          </div>
          <div class="progress-meta"><span>Descargado <span class="mono">${esc(formatBytes(task.downloaded_bytes))} / ${esc(formatSize(task.total_bytes))} · ${pct}%</span></span><span>Restante <span class="mono">${esc(formatEta(task.eta_secs))}</span></span></div>
        </div>
        <div class="insp-stats">
          <div class="stat"><span>Descargado</span><strong>${esc(formatBytes(task.downloaded_bytes))}</strong></div>
          <div class="stat"><span>Tamaño</span><strong>${esc(formatSize(task.total_bytes))}</strong></div>
          <div class="stat"><span>Velocidad</span><strong>${esc(speedText)}</strong></div>
          <div class="stat"><span>Restante</span><strong>${esc(formatEta(task.eta_secs))}</strong></div>
          <div class="stat"><span>Conexiones</span><strong>${connections} simultáneas</strong></div>
          <div class="stat"><span>Reanudación</span><strong>${task.status === "completed" ? "No aplica" : "Sí"}</strong></div>
        </div>
        </div>
        <div class="progress-right">
        <div class="seg-table-wrap">
          <div class="seg-table-title"><span>Progreso por ${connections} conexiones simultáneas</span><span class="mono">${pct}%</span></div>
          <table class="seg-table">
            <thead><tr><th style="width:56px">#</th><th>Descargado</th><th>Estado</th><th style="width:104px">Velocidad</th></tr></thead>
            <tbody>${rows}</tbody>
          </table>
        </div>
        </div>
        </div>
      </div>
      <footer class="modal-foot">
        <button class="btn btn-secondary" data-action="progress-pause" data-id="${esc(task.id)}">${icon(paused ? "play" : "pause")}${paused ? "Reanudar" : "Pausar"}</button>
        <button class="btn btn-ghost btn-ghost-danger" data-action="progress-cancel" data-id="${esc(task.id)}">${icon("close")}Cancelar</button>
        <span class="spacer"></span>
        <button class="btn btn-secondary" data-action="close-modal">${icon("eyeOff")}Ocultar</button>
      </footer>
    </section>
  </div>`;
}

function toggleRow(setting: string, checked: boolean, label: string, description: string): string {
  return `<div class="setting-row wrap"><div class="setting-copy"><strong>${label}</strong><span>${description}</span></div><label class="switch"><input type="checkbox" data-setting="${setting}" ${checked ? "checked" : ""} aria-label="${label}" /><span class="track"></span></label></div>`;
}

function segHtml(setting: string, options: { value: string; label: string }[], current: string): string {
  return `<div class="seg" role="group">${options
    .map(
      (option) =>
        `<button type="button" class="${option.value === current ? "on" : ""}" data-action="set-setting" data-setting="${setting}" data-value="${esc(option.value)}" aria-pressed="${option.value === current}">${esc(option.label)}</button>`,
    )
    .join("")}</div>`;
}

function settingsTabsHtml(active: SettingsTab): string {
  const tabs: { key: SettingsTab; label: string; icon: IconName }[] = [
    { key: "general", label: "General", icon: "options" },
    { key: "folders", label: "Carpetas", icon: "folder" },
    { key: "network", label: "Red y Cola", icon: "network" },
    { key: "browser", label: "Navegador", icon: "browser" },
    { key: "advanced", label: "Avanzado", icon: "build" },
  ];
  return `<div class="tabs" role="tablist" aria-label="Categorías de ajustes">${tabs
    .map(
      (tab) =>
        `<button class="tab ${tab.key === active ? "active" : ""}" role="tab" aria-selected="${tab.key === active}" data-action="settings-tab" data-tab="${tab.key}">${icon(tab.icon, 15)}${tab.label}</button>`,
    )
    .join("")}</div>`;
}

function settingsHtml(draft: AppSettings): string {
  const titleMap: Record<SettingsTab, string> = {
    general: "Ajustes generales de Nexus Download Manager",
    folders: "Ajustes de carpetas de Nexus Download Manager",
    network: "Ajustes de red y cola de Nexus Download Manager",
    browser: "Ajustes de navegador de Nexus Download Manager",
    advanced: "Ajustes avanzados de Nexus Download Manager",
  };
  return `<div class="modal-backdrop" data-action="backdrop">
    <section class="modal" role="dialog" aria-modal="true" aria-label="${titleMap[state.settingsTab]}">
      ${settingsTabsHtml(state.settingsTab)}
      <div class="modal-body">
        <div class="settings-panel" role="tabpanel">${settingsPanelHtml(state.settingsTab, draft)}</div>
      </div>
      <footer class="modal-foot">
        <button class="btn btn-ghost" data-action="close-modal">${icon("close")}Cancelar</button>
        <span class="spacer"></span>
        <button class="btn btn-primary" data-action="save-settings">${icon("save")}Guardar</button>
      </footer>
    </section>
  </div>`;
}

function settingsPanelHtml(tab: SettingsTab, draft: AppSettings): string {
  if (tab === "general") {
    const accent = draft.accent || "electric";
    const swatches = ACCENTS.map(
      (item) =>
        `<button type="button" class="swatch-pill ${accent === item.key ? "on" : ""}" data-action="set-setting" data-setting="accent" data-value="${item.key}"><span class="dot" style="background:${item.color}"></span>${item.label}</button>`,
    ).join("");
    return `
      <div class="group">
        <div class="group-title">Apariencia</div>
        <div class="setting-row wrap"><div class="setting-copy"><strong>Tema</strong><span>Predeterminado del sistema o forzado.</span></div><div class="setting-control">${segHtml("theme", [{ value: "system", label: "Sistema" }, { value: "dark", label: "Oscuro (Obsidian)" }, { value: "light", label: "Claro" }], draft.theme)}</div></div>
        <div class="setting-row"><div class="setting-copy"><strong>Color de acento</strong><span>Se aplica a botones, progreso y selección.</span></div><div class="setting-control"><div class="swatch-pills">${swatches}<label class="swatch-pill custom ${isHexColor(accent) ? "on" : ""}" title="Elegir color personalizado"><input type="color" data-setting="accent" value="${isHexColor(accent) ? accent : "#2563eb"}" aria-label="Color personalizado" />Personalizado</label></div></div></div>
        <div class="setting-row wrap"><div class="setting-copy"><strong>Efectos visuales</strong><span>Transparencia nativa y animaciones. En equipos con 4 GB de RAM o menos se usa superficie obsidiana sólida.</span></div><div class="setting-control">${segHtml("visual_effects", [{ value: "auto", label: "Automático (según gráfica)" }, { value: "full", label: "Completo (transparencia y animaciones)" }, { value: "light", label: "Ligero (sin transparencia ni animaciones)" }], draft.visual_effects)}</div></div>
      </div>
      <div class="group">
        <div class="group-title">Comportamiento</div>
        ${toggleRow("start_with_system", draft.start_with_system, "Iniciar con el sistema", "Abre Nexus Download Manager al iniciar la sesión.")}
        ${toggleRow("open_progress_automatically", draft.open_progress_automatically, "Abrir ventana de progreso automáticamente", "Muestra el avance al iniciar una descarga.")}
        ${toggleRow("confirm_browser_downloads", draft.confirm_browser_downloads, "Confirmar descargas desde navegador", "Pide confirmación antes de encolar enlaces interceptados.")}
        ${toggleRow("launch_gui_on_confirm", draft.launch_gui_on_confirm, "Abrir confirmación si la app está cerrada", "Inicia la ventana cuando el navegador envía una descarga.")}
        ${toggleRow("monitor_clipboard", draft.monitor_clipboard, "Monitor discreto de portapapeles (URLs y magnet)", "Detecta enlaces copiados para añadirlos con un clic.")}
      </div>`;
  }
  if (tab === "folders") {
    const baseDir = draft.default_dir || state.boot.download_dir || "";
    const categoryLines = CATEGORIES.map((category) => {
      const value = draft.category_dirs[category.key] || "";
      const placeholder = `${baseDir.replace(/\/$/, "")}/${category.folder}`;
      return `<div class="category-line">
        <label>${icon(category.icon, 14)}${category.label}</label>
        <input class="input mono-input" data-setting="category_dirs.${category.key}" value="${esc(value)}" placeholder="${esc(placeholder)}" spellcheck="false" />
        <button class="btn btn-secondary btn-sm" data-action="pick-folder" data-setting="category_dirs.${category.key}" title="Elegir carpeta de ${category.label}">${icon("folderOpen", 14)}Examinar</button>
      </div>`;
    }).join("");
    return `
      <div class="group">
        <div class="group-title">Rutas principales</div>
        <div class="setting-row wrap"><div class="setting-copy"><strong>Carpeta predeterminada</strong><span>Destino de las descargas nuevas.</span></div><div class="setting-control grow"><div class="input-row"><input class="input mono-input" data-setting="default_dir" value="${esc(draft.default_dir || "")}" placeholder="${esc(state.boot.download_dir)}" spellcheck="false" /><button class="btn btn-secondary btn-sm" data-action="pick-folder" data-setting="default_dir">${icon("folderOpen", 14)}Examinar…</button></div></div></div>
        <div class="setting-row wrap"><div class="setting-copy"><strong>Carpeta temporal</strong><span>Archivos parciales durante la descarga (opcional).</span></div><div class="setting-control grow"><div class="input-row"><input class="input mono-input" data-setting="temp_dir" value="${esc(draft.temp_dir || "")}" placeholder="Junto al archivo final" spellcheck="false" /><button class="btn btn-secondary btn-sm" data-action="pick-folder" data-setting="temp_dir">${icon("folderOpen", 14)}Examinar…</button></div></div></div>
      </div>
      <div class="group">
        <div class="group-title">Organización automática</div>
        ${toggleRow("remember_category_folder", draft.remember_category_folder, "Clasificar por categoría", "Guarda cada descarga en la carpeta de su categoría.")}
        <div class="category-grid">${categoryLines}</div>
      </div>
      <div class="group">
        <div class="group-title">Archivos duplicados</div>
        <div class="radio-list">
          <label class="radio-row"><input type="radio" name="duplicate_policy" data-setting="duplicate_policy" value="ask" ${draft.duplicate_policy === "ask" ? "checked" : ""} />Preguntar siempre</label>
          <label class="radio-row"><input type="radio" name="duplicate_policy" data-setting="duplicate_policy" value="rename" ${draft.duplicate_policy === "rename" ? "checked" : ""} />Renombrar automáticamente</label>
          <label class="radio-row"><input type="radio" name="duplicate_policy" data-setting="duplicate_policy" value="overwrite" ${draft.duplicate_policy === "overwrite" ? "checked" : ""} />Sobrescribir existente</label>
        </div>
      </div>`;
  }
  if (tab === "network") {
    const limitOptions = LIMIT_OPTIONS.map((option) => ({ value: String(option.value), label: option.label }));
    const proxyMode = draft.proxy_mode;
    const showProxy = proxyMode === "http" || proxyMode === "socks5";
    return `
      <div class="group">
        <div class="group-title">Cola y rendimiento</div>
        <div class="setting-row wrap"><div class="setting-copy"><strong>Descargas simultáneas</strong><span>Máximo de tareas activas a la vez.</span></div><div class="setting-control">${segHtml("max_concurrent_downloads", [1, 2, 3, 4, 5, 6, 8].map((n) => ({ value: String(n), label: String(n) })), String(draft.max_concurrent_downloads))}</div></div>
        <div class="setting-row wrap"><div class="setting-copy"><strong>Límite global de velocidad</strong><span>0 = ilimitado. El motor ajusta buffers y conexiones dinámicamente.</span></div><div class="setting-control">${segHtml("global_speed_limit_bps", limitOptions, String(draft.global_speed_limit_bps || 0))}</div></div>
      </div>
      <div class="group">
        <div class="group-title">Proxy de red</div>
        <div class="setting-row wrap"><div class="setting-copy"><strong>Modo de proxy</strong><span>Se aplica al motor nativo y a los componentes multimedia.</span></div><div class="setting-control">${segHtml("proxy_mode", [{ value: "none", label: "Sin proxy" }, { value: "system", label: "Sistema" }, { value: "http", label: "HTTP / HTTPS" }, { value: "socks5", label: "SOCKS5" }], proxyMode)}</div></div>
        ${
          showProxy
            ? `<div class="setting-row wrap"><div class="setting-copy"><strong>Servidor de proxy</strong><span>${proxyMode === "socks5" ? "Ejemplo: socks5://127.0.0.1:1080" : "Ejemplo: http://127.0.0.1:8080"}</span></div><div class="setting-control grow"><input class="input mono-input" data-setting="proxy_url" value="${esc(draft.proxy_url)}" placeholder="${proxyMode === "socks5" ? "socks5://127.0.0.1:1080" : "http://127.0.0.1:8080"}" spellcheck="false" /></div></div>`
            : `<p class="hint" style="padding: 0 0 10px">${proxyMode === "system" ? "Se usa el proxy configurado en el sistema operativo y sus variables de entorno." : "Las conexiones salen directamente, sin proxy."}</p>`
        }
      </div>`;
  }
  if (tab === "browser") {
    return `
      <div class="group">
        <div class="group-title">Integración con navegadores</div>
        <div class="notice ${state.boot.extension_registered ? "ok" : "info"}">${icon(state.boot.extension_registered ? "checkCircle" : "browser")}<div>${
          state.boot.extension_registered
            ? `<strong>Host nativo ${esc(state.boot.host_name)} registrado correctamente.</strong> Chrome, Chromium, Brave, Edge, Vivaldi, Opera, Firefox, LibreWolf, Waterfox, Floorp y Zen pueden enviar descargas.`
            : `Registra el host nativo <strong>${esc(state.boot.host_name)}</strong> para capturar descargas de Chrome, Chromium, Brave, Edge, Vivaldi, Opera, Firefox, LibreWolf, Waterfox, Floorp y Zen.`
        }</div></div>
        <div class="id-row"><div class="id-copy"><span class="field-label">ID Chromium</span><span class="code">${esc(state.boot.chromium_extension_id)}</span></div><button class="btn btn-secondary btn-sm" data-action="copy" data-copy="${esc(state.boot.chromium_extension_id)}">${icon("copy", 14)}Copiar ID</button></div>
        <div class="id-row"><div class="id-copy"><span class="field-label">ID Firefox</span><span class="code">${esc(state.boot.firefox_gecko_id)}</span></div><button class="btn btn-secondary btn-sm" data-action="copy" data-copy="${esc(state.boot.firefox_gecko_id)}">${icon("copy", 14)}Copiar ID</button></div>
        <div class="id-row"><div class="id-copy"><span class="field-label">Host nativo</span><span class="code">${esc(state.boot.host_name)}</span></div><button class="btn btn-primary btn-sm" data-action="register-hosts">${icon("browser", 14)}Registrar navegadores</button></div>
        ${state.boot.extension_registered ? `<div class="id-row"><div class="id-copy"><span class="setting-copy"><span>¿Ya no usas la extensión?</span></span></div><button class="btn btn-secondary btn-sm" data-action="remove-hosts">Quitar registro</button></div>` : ""}
      </div>`;
  }
  const sidecars = state.sidecars;
  const sidecarRows = sidecars
    ? sidecars.sidecars
        .map((item) => {
          const ok = item.available;
          const origin = item.origin === "bundled" ? "Incluido" : item.origin === "user" ? "Usuario" : item.origin === "system" ? "Sistema" : "";
          return `<div class="sidecar-row ${ok ? "" : "off"}"><span class="state-dot"></span><strong>${esc(item.name)}</strong><span class="meta">${ok ? `${esc(item.version || "Disponible")}${origin ? ` · ${origin}` : ""}` : "No encontrado"}</span></div>`;
        })
        .join("")
    : `<div class="hint">Comprobando componentes multimedia…</div>`;
  return `
    <div class="group">
      <div class="group-title">Cola al finalizar</div>
      <div class="setting-row wrap"><div class="setting-copy"><strong>Al finalizar la cola</strong><span>Acción opcional cuando terminan todas las descargas.</span></div><div class="setting-control">${segHtml("queue_done_action", [{ value: "none", label: "No hacer nada" }, { value: "quit", label: "Cerrar la app" }, { value: "suspend", label: "Suspender sistema" }, { value: "shutdown", label: "Apagar equipo" }], draft.queue_done_action)}</div></div>
    </div>
    <div class="group">
      <div class="group-title">Componentes multimedia</div>
      <p class="hint" style="padding: 0 0 8px">Opcionales para streams y descargas avanzadas. El motor nativo no necesita ninguno.</p>
      <div class="sidecar-list">${sidecarRows}</div>
    </div>
    <div class="group">
      <div class="group-title">Valores de fábrica</div>
      <div class="setting-row wrap"><div class="setting-copy"><strong>Restablecer ajustes</strong><span>Vuelve a la configuración inicial de Obsidian Blue.</span></div><div class="setting-control"><button class="btn btn-secondary btn-sm" data-action="reset-settings">${icon("refresh", 14)}Restablecer</button></div></div>
    </div>`;
}

function refreshHtml(): string {
  const data = refreshTaskData();
  return `<div class="modal-backdrop" data-action="backdrop">
    <section class="modal narrow" role="dialog" aria-modal="true" aria-labelledby="refresh-title">
      <header class="modal-head">
        <div class="modal-icon">${icon("link", 20)}</div>
        <div class="modal-head-copy">
          <h2 id="refresh-title">Refrescar enlace expirado</h2>
          <p>Tarea: ${esc(data.filename)}</p>
        </div>
        <button class="btn btn-ghost btn-icon modal-close" data-action="close-modal" aria-label="Cerrar diálogo" title="Cerrar">${icon("close")}</button>
      </header>
      <div class="modal-body">
        <div class="notice info">${icon("info")}<div>Se conservan <strong>${esc(formatBytes(data.downloaded))}</strong> ya descargados. Solo se renueva el origen del archivo.</div></div>
        <div class="field">
          <label for="refresh-url">Enlace nuevo</label>
          <input id="refresh-url" class="input mono-input" data-refresh-field="url" value="${esc(data.url)}" placeholder="https://…" spellcheck="false" autocomplete="off" />
        </div>
        <div class="field">
          <label for="refresh-cookies">Cookies</label>
          <textarea id="refresh-cookies" class="textarea" data-refresh-field="cookies" placeholder="Opcional (se envía como Cookie)" spellcheck="false"></textarea>
        </div>
        <div class="field">
          <label for="refresh-headers">Cabeceras</label>
          <textarea id="refresh-headers" class="textarea" data-refresh-field="headers" placeholder="Opcional: Referer: https://...&#10;Authorization: Bearer ..." spellcheck="false"></textarea>
        </div>
      </div>
      <footer class="modal-foot">
        <button class="btn btn-ghost" data-action="close-modal">Cancelar</button>
        <span class="spacer"></span>
        <button class="btn btn-primary" data-action="refresh-apply">${icon("refresh")}Refrescar enlace</button>
      </footer>
    </section>
  </div>`;
}

function shutdownHtml(shutdown: ShutdownState): string {
  const p = Math.max(0, Math.min(1, shutdown.remaining / shutdown.total));
  return `<div class="modal-backdrop" data-action="backdrop">
    <section class="modal small" role="alertdialog" aria-modal="true" aria-labelledby="shutdown-title">
      <div class="shutdown">
        <div class="shutdown-icon">${icon("power", 22)}</div>
        <h2 id="shutdown-title">Todas las descargas han finalizado</h2>
        <p>Acción programada: ${esc(shutdown.label)} en</p>
        <div class="count" id="shutdown-count">${shutdown.remaining} s</div>
        <div class="countdown-track" aria-hidden="true"><i id="shutdown-bar" style="--p: ${p.toFixed(3)}"></i></div>
        <div class="shutdown-actions">
          <button class="btn btn-secondary" data-action="shutdown-cancel">Cancelar</button>
          <button class="btn btn-primary" data-action="shutdown-now">${icon("power")}Ejecutar ahora</button>
        </div>
      </div>
    </section>
  </div>`;
}

/* ------------------------------------------------------------- dialogs ops */

function openAddDialog(prefill = ""): void {
  state.confirm = {
    confirmId: "",
    url: prefill,
    finalUrl: "",
    filename: prefill ? decodeURIComponent(basename(prefill.split("?")[0])) : "",
    totalBytes: 0,
    contentType: "",
    resumable: false,
    htmlPage: false,
    category: prefill ? categoryFromFilename(prefill) : "comprimido",
    destDir:
      (prefill && state.settings.remember_category_folder && state.settings.category_dirs[categoryFromFilename(prefill)]) ||
      state.settings.default_dir ||
      state.boot.download_dir ||
      "",
    hashAlgo: "none",
    hashValue: "",
    loading: false,
    kind: "Archivo",
  };
  state.ctxMenu = null;
  renderCtxMenu();
  state.screen = "confirm";
  renderOverlay();
  if (prefill && /^https?:\/\//i.test(prefill)) {
    void probeIntoConfirm(prefill);
  }
}

function applyProbeToConfirm(confirm: ConfirmState, probe: ProbeResult): void {
  if (probe.filename) confirm.filename = probe.filename;
  confirm.finalUrl = probe.final_url || "";
  confirm.totalBytes = probe.total_bytes || 0;
  confirm.contentType = probe.content_type || "";
  confirm.resumable = Boolean(probe.resumable);
  confirm.htmlPage = Boolean(probe.html_page || (probe.content_type || "").toLowerCase().includes("text/html"));
  confirm.category = confirm.htmlPage ? "otros" : probe.category || categoryFromFilename(confirm.filename);
  if (probe.suggested_dir && state.settings.remember_category_folder) {
    confirm.destDir = probe.suggested_dir;
  } else if (state.settings.remember_category_folder) {
    confirm.destDir = state.settings.category_dirs[confirm.category] || confirm.destDir;
  }
}

async function probeIntoConfirm(url: string): Promise<void> {
  const confirm = state.confirm;
  if (!confirm) return;
  confirm.loading = true;
  renderOverlay();
  try {
    const probe = await backend.probeUrl(url);
    if (state.confirm !== confirm) return;
    if (probe.ok === false && probe.error) {
      toast(probe.error, "error");
    } else {
      applyProbeToConfirm(confirm, probe);
    }
  } catch (error) {
    if (state.confirm !== confirm) return;
    toast(String(error), "error");
  }
  confirm.loading = false;
  if (state.screen === "confirm") renderOverlay();
}

function openConfirmFromItem(item: ConfirmItem): void {
  state.confirm = {
    confirmId: item.confirm_id,
    url: item.url,
    finalUrl: item.final_url || "",
    filename: item.filename,
    totalBytes: 0,
    contentType: "",
    resumable: false,
    htmlPage: false,
    category: item.category || categoryFromFilename(item.filename),
    destDir: item.dest_dir || state.settings.default_dir || state.boot.download_dir || "",
    hashAlgo: "none",
    hashValue: "",
    loading: true,
    kind: kindLabel({ category: item.category || categoryFromFilename(item.filename) }),
  };
  state.screen = "confirm";
  renderOverlay();
  void probeIntoConfirm(item.url);
}

async function startConfirm(paused: boolean): Promise<void> {
  const confirm = state.confirm;
  if (!confirm || !confirm.url.trim()) return;
  const expectedHash =
    confirm.hashAlgo !== "none" && confirm.hashValue.trim()
      ? `${confirm.hashAlgo}:${confirm.hashValue.trim()}`
      : undefined;
  try {
    if (confirm.confirmId) {
      await backend.confirmResolve(
        confirm.confirmId,
        paused ? "later" : "start",
        confirm.filename || undefined,
        confirm.destDir || undefined,
        expectedHash,
      );
    } else {
      await backend.taskAdd({
        url: confirm.url.trim(),
        finalUrl: confirm.finalUrl || null,
        filename: confirm.filename || null,
        destDir: confirm.destDir || null,
        expectedHash: expectedHash || null,
        paused,
      });
    }
    closeModal();
    toast(paused ? "Descarga añadida a la cola en pausa." : "Descarga añadida a la cola.", "ok");
  } catch (error) {
    toast(String(error), "error");
  }
}

function openProgress(taskId: string): void {
  const task = state.tasks.find((item) => item.id === taskId);
  void task;
  state.progressTaskId = taskId;
  state.progressFixture = false;
  state.screen = "progress";
  renderOverlay();
}

function openSettings(tab: SettingsTab = "general"): void {
  state.settingsTab = tab;
  state.settingsDraft = structuredClone(state.settings);
  state.screen = "settings";
  renderOverlay();
  if (!state.sidecars) {
    void backend
      .sidecarsStatus()
      .then((response) => {
        state.sidecars = response;
        if (state.screen === "settings" && state.settingsTab === "advanced") renderOverlay();
      })
      .catch(() => undefined);
  }
}

function openRefresh(taskId?: string): void {
  state.refreshTaskId = taskId || "__fixture";
  state.screen = "refresh";
  renderOverlay();
}

function openShutdown(action: ShutdownState["action"], label: string, startSeconds = 30): void {
  if (state.shutdown?.timer) window.clearInterval(state.shutdown.timer);
  state.shutdown = { action, label, remaining: startSeconds, total: 30 > startSeconds ? 30 : startSeconds, timer: null };
  state.screen = "shutdown";
  renderOverlay();
  startShutdownTimer();
}

function startShutdownTimer(): void {
  const shutdown = state.shutdown;
  if (!shutdown) return;
  if (shutdown.timer) window.clearInterval(shutdown.timer);
  shutdown.timer = window.setInterval(() => {
    if (!state.shutdown) return;
    state.shutdown.remaining -= 1;
    const count = byId("shutdown-count");
    const bar = byId("shutdown-bar");
    if (count) count.textContent = `${Math.max(0, state.shutdown.remaining)} s`;
    if (bar) bar.style.setProperty("--p", String(Math.max(0, state.shutdown.remaining / state.shutdown.total)));
    if (state.shutdown.remaining <= 0) {
      const action = state.shutdown.action;
      window.clearInterval(state.shutdown.timer ?? undefined);
      state.shutdown.timer = null;
      void executePower(action);
    }
  }, 1000);
}

async function executePower(action: ShutdownState["action"]): Promise<void> {
  if (state.shutdown?.timer) window.clearInterval(state.shutdown.timer);
  const label = state.shutdown?.label || "";
  state.shutdown = null;
  state.screen = "main";
  renderOverlay();
  try {
    await backend.systemPower(action);
    toast(action === "quit" ? "Cerrando Nexus Download Manager…" : `${label}: acción ejecutada.`, "ok");
  } catch (error) {
    toast(String(error), "error");
  }
}

/* --------------------------------------------------------------- actions */

async function actPause(task: Task | null): Promise<void> {
  try {
    if (task) await backend.taskPause(task.id);
    else {
      for (const item of state.tasks.filter(isActive)) await backend.taskPause(item.id);
    }
    toast(task ? "Descarga pausada." : "Descargas activas pausadas.", "ok");
  } catch (error) {
    toast(String(error), "error");
  }
}

async function actResume(task: Task | null): Promise<void> {
  try {
    if (task) {
      if (task.status === "failed" || task.status === "cancelled" || task.status === "expired_link") await backend.taskRetry(task.id);
      else await backend.taskResume(task.id);
    } else {
      const paused = state.tasks.filter((item) => item.status === "paused");
      for (const item of paused) await backend.taskResume(item.id);
    }
    toast(task ? "Descarga reanudada." : "Descargas en pausa reanudadas.", "ok");
  } catch (error) {
    toast(String(error), "error");
  }
}

async function actRemove(task: Task | null): Promise<void> {
  if (!task) return;
  try {
    await backend.taskRemove(task.id, false);
    toast("Descarga eliminada de la lista.", "ok");
  } catch (error) {
    toast(String(error), "error");
  }
}

async function actClearCompleted(): Promise<void> {
  try {
    await backend.taskClearCompleted();
    toast("Descargas completadas eliminadas.", "ok");
  } catch (error) {
    toast(String(error), "error");
  }
}

async function applyAccent(key: string): Promise<void> {
  state.settings = { ...state.settings, accent: key };
  if (state.settingsDraft) state.settingsDraft = { ...state.settingsDraft, accent: key };
  applyDocumentPrefs();
  try {
    const saved = await backend.saveSettings(state.settings);
    state.settings = saved;
    state.boot.settings = saved;
  } catch (error) {
    toast(String(error), "error");
  }
  refreshInspector();
  if (state.screen === "settings") renderOverlay();
}

async function setSpeedLimitFromSelect(value: number): Promise<void> {
  try {
    await backend.speedLimitSet(value);
    state.settings = { ...state.settings, global_speed_limit_bps: value };
    const saved = await backend.saveSettings(state.settings);
    state.settings = saved;
    state.boot.settings = saved;
    refreshStatusbar();
    toast(value === 0 ? "Límite de velocidad: ilimitado." : `Límite de velocidad: ${formatBytes(value)}/s.`, "ok");
  } catch (error) {
    toast(String(error), "error");
  }
}

function taskForAction(id: string | undefined): Task | null {
  if (!id) return selectedTask();
  return state.tasks.find((task) => task.id === id) || null;
}

async function runAction(action: string, target: ActionTarget, event: Event): Promise<void> {
  switch (action) {
    case "toggle-sidebar":
      state.sidebarOpen = !state.sidebarOpen;
      byId("workspace")?.classList.toggle("sidebar-open", state.sidebarOpen);
      return;
    case "set-filter":
      state.filter = target.dataset.filter || "all";
      state.sidebarOpen = false;
      refreshSidebar();
      renderListRegion();
      refreshInspector();
      refreshStatusbar();
      return;
    case "sort": {
      const column = (target.dataset.col || "name") as UiState["sortColumn"];
      if (state.sortColumn === column) state.sortDesc = !state.sortDesc;
      else {
        state.sortColumn = column;
        state.sortDesc = false;
      }
      renderListRegion();
      return;
    }
    case "open-add":
      openAddDialog(state.clipboardPending || "");
      state.clipboardPending = null;
      return;
    case "pause-selected": {
      const selected = selectedTask();
      await actPause(selected && (isActive(selected) || selected.status === "queued") ? selected : null);
      return;
    }
    case "resume-selected": {
      const selected = selectedTask();
      await actResume(selected && selected.status !== "downloading" ? selected : null);
      return;
    }
    case "remove-selected":
      await actRemove(selectedTask());
      return;
    case "clear-completed":
      await actClearCompleted();
      return;
    case "open-settings":
      openSettings("general");
      return;
    case "open-browser-settings":
      openSettings("browser");
      return;
    case "select-task": {
      const id = target.dataset.id || target.closest<HTMLElement>(".row")?.dataset.id || "";
      if (!id) return;
      state.selectedId = id;
      state.ctxMenu = null;
      renderCtxMenu();
      refreshListRegion();
      refreshInspector();
      const toolbar = byId("toolbar");
      if (toolbar) toolbar.innerHTML = toolbarHtml();
      return;
    }
    case "row-pause": {
      event.stopPropagation();
      await actPause(taskForAction(target.dataset.id));
      return;
    }
    case "row-resume": {
      event.stopPropagation();
      await actResume(taskForAction(target.dataset.id));
      return;
    }
    case "row-folder": {
      event.stopPropagation();
      const task = taskForAction(target.dataset.id);
      if (!task) return;
      try {
        await backend.openPath(task.dest_dir || state.boot.download_dir, false);
      } catch (error) {
        toast(String(error), "error");
      }
      return;
    }
    case "row-progress": {
      event.stopPropagation();
      const task = taskForAction(target.dataset.id);
      if (task) openProgress(task.id);
      return;
    }
    case "row-remove": {
      event.stopPropagation();
      await actRemove(taskForAction(target.dataset.id));
      return;
    }
    case "copy-url":
      try {
        await backend.copyText(target.dataset.url || "");
        toast("URL copiada al portapapeles.", "ok");
      } catch (error) {
        toast(String(error), "error");
      }
      return;
    case "copy":
      try {
        await backend.copyText(target.dataset.copy || "");
        toast("Copiado al portapapeles.", "ok");
      } catch (error) {
        toast(String(error), "error");
      }
      return;
    case "accent-set":
      await applyAccent(target.dataset.value || "electric");
      return;
    case "close-inspector":
      state.selectedId = "";
      refreshSelectedState();
      return;
    case "open-refresh":
      openRefresh(target.dataset.id);
      return;
    case "open-shutdown":
      openShutdown("shutdown", "Apagar equipo");
      return;
    case "ctx-task-pause": {
      const task = taskForAction(state.ctxMenu?.taskId);
      state.ctxMenu = null;
      renderCtxMenu();
      await actPause(task);
      return;
    }
    case "ctx-task-resume": {
      const task = taskForAction(state.ctxMenu?.taskId);
      state.ctxMenu = null;
      renderCtxMenu();
      await actResume(task);
      return;
    }
    case "ctx-task-progress": {
      const task = taskForAction(state.ctxMenu?.taskId);
      state.ctxMenu = null;
      renderCtxMenu();
      if (task) openProgress(task.id);
      return;
    }
    case "ctx-task-folder": {
      const task = taskForAction(state.ctxMenu?.taskId);
      state.ctxMenu = null;
      renderCtxMenu();
      if (task) {
        try {
          await backend.openPath(task.dest_dir || state.boot.download_dir, false);
        } catch (error) {
          toast(String(error), "error");
        }
      }
      return;
    }
    case "ctx-task-copy": {
      const task = taskForAction(state.ctxMenu?.taskId);
      state.ctxMenu = null;
      renderCtxMenu();
      if (task) {
        await backend.copyText(task.url);
        toast("URL copiada al portapapeles.", "ok");
      }
      return;
    }
    case "ctx-task-refresh": {
      const id = state.ctxMenu?.taskId;
      state.ctxMenu = null;
      renderCtxMenu();
      openRefresh(id);
      return;
    }
    case "ctx-task-remove": {
      const task = taskForAction(state.ctxMenu?.taskId);
      state.ctxMenu = null;
      renderCtxMenu();
      await actRemove(task);
      return;
    }
    case "backdrop":
      if (event.target === target) closeModal();
      return;
    case "close-modal":
      closeModal();
      return;
    case "confirm-browse": {
      if (!state.confirm) return;
      const folder = await backend.pickFolder(state.confirm.destDir, "Carpeta de destino");
      if (folder && state.confirm) {
        state.confirm.destDir = folder;
        const input = byId<HTMLInputElement>("confirm-dir");
        if (input) input.value = folder;
      }
      return;
    }
    case "confirm-start":
      await startConfirm(false);
      return;
    case "confirm-later":
      await startConfirm(true);
      return;
    case "progress-pause": {
      const task = taskForAction(target.dataset.id) || progressTask();
      if (!task) return;
      if (task.status === "downloading") await backend.taskPause(task.id).catch((error) => toast(String(error), "error"));
      else await backend.taskResume(task.id).catch((error) => toast(String(error), "error"));
      if (state.screen === "progress") renderOverlay();
      return;
    }
    case "progress-cancel": {
      const task = taskForAction(target.dataset.id) || progressTask();
      if (!task) return;
      try {
        await backend.taskCancel(task.id);
        closeModal();
        toast("Descarga cancelada.", "ok");
      } catch (error) {
        toast(String(error), "error");
      }
      return;
    }
    case "settings-tab":
      state.settingsTab = (target.dataset.tab || "general") as SettingsTab;
      renderOverlay();
      return;
    case "set-setting": {
      const draft = state.settingsDraft;
      if (!draft) return;
      const setting = target.dataset.setting || "";
      const raw = target.dataset.value || "";
      let value: unknown = raw;
      if (setting === "max_concurrent_downloads" || setting === "global_speed_limit_bps") value = Number(raw) || 0;
      setDotted(draft as unknown as Record<string, unknown>, setting, value);
      renderOverlay();
      return;
    }
    case "pick-folder": {
      const draft = state.settingsDraft;
      if (!draft) return;
      const setting = target.dataset.setting || "default_dir";
      const current = String(getDotted(draft as unknown as Record<string, unknown>, setting) || draft.default_dir || state.boot.download_dir || "");
      const folder = await backend.pickFolder(current, "Elegir carpeta");
      if (folder) {
        setDotted(draft as unknown as Record<string, unknown>, setting, folder);
        renderOverlay();
      }
      return;
    }
    case "reset-settings":
      state.settingsDraft = { ...DEFAULT_SETTINGS, category_dirs: {}, default_dir: state.boot.download_dir || null };
      renderOverlay();
      toast("Valores de fábrica restaurados. Pulsa Guardar para aplicarlos.", "info");
      return;
    case "save-settings":
      await saveSettingsDraft();
      return;
    case "register-hosts":
      try {
        const result = await backend.installBrowserHosts();
        state.boot.extension_registered = true;
        const installed = (result as { installed?: number } | null)?.installed;
        toast(installed ? `Host registrado en ${installed} navegadores.` : "Host nativo registrado.", "ok");
        refreshStatusbar();
        if (state.screen === "settings") renderOverlay();
      } catch (error) {
        toast(String(error), "error");
      }
      return;
    case "remove-hosts":
      try {
        await backend.removeBrowserHosts();
        state.boot.extension_registered = false;
        toast("Registro del host nativo eliminado.", "ok");
        refreshStatusbar();
        if (state.screen === "settings") renderOverlay();
      } catch (error) {
        toast(String(error), "error");
      }
      return;
    case "refresh-apply":
      await applyRefresh();
      return;
    case "shutdown-cancel":
      if (state.shutdown?.timer) window.clearInterval(state.shutdown.timer);
      closeModal();
      toast("Apagado programado cancelado.", "info");
      return;
    case "shutdown-now":
      if (state.shutdown) await executePower(state.shutdown.action);
      return;
    case "window-minimize":
      await backend.windowMinimize().catch(() => undefined);
      return;
    case "window-maximize":
      await backend.windowToggleMaximize().catch(() => undefined);
      return;
    case "window-close":
      await backend.windowClose().catch(() => undefined);
      return;
    default:
      return;
  }
}

async function saveSettingsDraft(): Promise<void> {
  const draft = state.settingsDraft;
  if (!draft) return;
  if ((draft.proxy_mode === "http" || draft.proxy_mode === "socks5") && !draft.proxy_url.trim()) {
    toast("Indica la URL del proxy o elige «Sin proxy».", "error");
    return;
  }
  try {
    if (draft.proxy_mode === "http" || draft.proxy_mode === "socks5") {
      const normalized = await backend.validateProxy(draft.proxy_mode, draft.proxy_url);
      if (typeof normalized === "string" && normalized) draft.proxy_url = normalized;
    }
    const saved = await backend.saveSettings(draft);
    state.settings = saved;
    state.boot.settings = saved;
    try {
      const fresh = await backend.bootstrap();
      state.boot = fresh;
      state.settings = fresh.settings;
      state.boot.settings = fresh.settings;
    } catch {
      /* keep saved preferences */
    }
    applyDocumentPrefs();
    closeModal();
    toast("Ajustes guardados.", "ok");
  } catch (error) {
    toast(String(error), "error");
  }
}

async function applyRefresh(): Promise<void> {
  const url = byId<HTMLInputElement>("refresh-url")?.value.trim() || "";
  const cookies = byId<HTMLTextAreaElement>("refresh-cookies")?.value.trim() || "";
  const headers = byId<HTMLTextAreaElement>("refresh-headers")?.value.trim() || "";
  if (!url) {
    toast("Escribe el enlace nuevo.", "error");
    return;
  }
  try {
    if (state.refreshTaskId && state.refreshTaskId !== "__fixture") {
      await backend.refreshSource(state.refreshTaskId, url, cookies || undefined, headers || undefined);
      toast("Enlace actualizado. La descarga continuará desde lo ya descargado.", "ok");
    } else {
      await new Promise((resolve) => setTimeout(resolve, 150));
      toast("Enlace actualizado. La descarga continuará desde lo ya descargado.", "ok");
    }
    closeModal();
  } catch (error) {
    toast(String(error), "error");
  }
}

/* ------------------------------------------------------------ event wiring */

function renderCtxMenu(): void {
  const existing = byId("ctx-menu");
  if (existing) existing.remove();
  if (!state.ctxMenu) return;
  const task = state.tasks.find((item) => item.id === state.ctxMenu?.taskId);
  if (!task) return;
  const canPause = isActive(task) || task.status === "queued";
  const menu = document.createElement("div");
  menu.id = "ctx-menu";
  menu.className = "ctx-menu";
  menu.setAttribute("role", "menu");
  const x = Math.min(state.ctxMenu.x, window.innerWidth - 216);
  const y = Math.min(state.ctxMenu.y, window.innerHeight - 300);
  menu.style.left = `${Math.max(8, x)}px`;
  menu.style.top = `${Math.max(8, y)}px`;
  menu.innerHTML = `
    ${
      canPause
        ? `<button class="ctx-item" role="menuitem" data-action="ctx-task-pause">${icon("pause", 15)}Pausar</button>`
        : `<button class="ctx-item" role="menuitem" data-action="ctx-task-resume">${icon("play", 15)}${task.status === "paused" ? "Reanudar" : "Reintentar"}</button>`
    }
    <button class="ctx-item" role="menuitem" data-action="ctx-task-progress">${icon("external", 15)}Ver progreso</button>
    <button class="ctx-item" role="menuitem" data-action="ctx-task-folder">${icon("folderOpen", 15)}Abrir carpeta</button>
    <button class="ctx-item" role="menuitem" data-action="ctx-task-copy">${icon("copy", 15)}Copiar URL</button>
    <button class="ctx-item" role="menuitem" data-action="ctx-task-refresh">${icon("refresh", 15)}Refrescar enlace…</button>
    <button class="ctx-item" role="menuitem" data-action="open-shutdown">${icon("power", 15)}Apagado programado…</button>
    <div class="ctx-sep"></div>
    <button class="ctx-item danger" role="menuitem" data-action="ctx-task-remove">${icon("trash", 15)}Eliminar</button>`;
  document.body.appendChild(menu);
}

function setDropActive(active: boolean): void {
  state.dropActive = active;
  const overlay = byId("drop-overlay");
  if (overlay) overlay.classList.toggle("hidden", !active);
}

async function handleDroppedUrls(urls: string[], paths: string[]): Promise<void> {
  const candidates = [...urls, ...paths].map((value) => value.trim()).filter(Boolean);
  if (candidates.length === 0) return;
  const first = candidates[0];
  if (candidates.length > 1) toast(`${candidates.length} elementos recibidos; se añaden a la cola.`, "info");
  if (candidates.length > 1 && isTauriRuntime) {
    for (const url of candidates) {
      try {
        await backend.taskAdd({ url, paused: state.settings.confirm_browser_downloads });
      } catch (error) {
        toast(String(error), "error");
      }
    }
    return;
  }
  openAddDialog(first);
}

function bindEvents(): void {
  document.addEventListener("click", (event) => {
    const target = event.target as HTMLElement | null;
    if (!target) return;
    const actionEl = target.closest<HTMLElement>("[data-action]");
    if (!actionEl) {
      if (state.ctxMenu) {
        state.ctxMenu = null;
        renderCtxMenu();
      }
      return;
    }
    const action = actionEl.dataset.action || "";
    if (!action.startsWith("ctx-task") && state.ctxMenu && action !== "select-task") {
      state.ctxMenu = null;
      renderCtxMenu();
    }
    void runAction(action, actionEl, event);
  });

  document.addEventListener("contextmenu", (event) => {
    const target = event.target as HTMLElement | null;
    const row = target?.closest<HTMLElement>(".row");
    if (!row) return;
    event.preventDefault();
    const id = row.dataset.id || "";
    if (!id) return;
    state.selectedId = id;
    refreshListRegion();
    refreshInspector();
    state.ctxMenu = { x: event.clientX, y: event.clientY, taskId: id };
    renderCtxMenu();
  });

  document.addEventListener("dblclick", (event) => {
    const target = event.target as HTMLElement | null;
    if (target?.closest("[data-action]") && !target.closest(".row-name")) return;
    const row = target?.closest<HTMLElement>(".row");
    if (row?.dataset.id) openProgress(row.dataset.id);
  });

  document.addEventListener("input", (event) => {
    const target = event.target as HTMLInputElement | HTMLTextAreaElement | null;
    if (!target) return;
    if (target.id === "search-input") {
      state.query = target.value;
      renderListRegion();
      refreshInspector();
      return;
    }
    if (target.dataset.confirmField && state.confirm) {
      const field = target.dataset.confirmField as keyof ConfirmState;
      (state.confirm as unknown as Record<string, unknown>)[field] = target.value;
      if (field === "category") {
        state.confirm.category = target.value;
      }
      if (field === "hashAlgo") {
        state.confirm.hashAlgo = target.value as ConfirmState["hashAlgo"];
        const hashInput = byId<HTMLInputElement>("confirm-hash-value");
        if (hashInput) hashInput.disabled = state.confirm.hashAlgo === "none";
      }
      const startBtn = document.querySelector<HTMLButtonElement>('[data-action="confirm-start"]');
      const laterBtn = document.querySelector<HTMLButtonElement>('[data-action="confirm-later"]');
      const enabled = target.value.trim().length > 0;
      if (field === "url" && startBtn && laterBtn) {
        startBtn.disabled = !enabled || state.confirm.loading;
        laterBtn.disabled = !enabled;
      }
      return;
    }
    if (target.dataset.setting && state.settingsDraft && target instanceof HTMLInputElement) {
      void applyDraftInput(target);
    }
  });

  document.addEventListener("change", (event) => {
    const target = event.target as HTMLElement | null;
    if (!target) return;
    if (target.id === "limit-select" && target instanceof HTMLSelectElement) {
      void setSpeedLimitFromSelect(Number(target.value) || 0);
      return;
    }
    if (target instanceof HTMLSelectElement && target.dataset.confirmField && state.confirm) {
      const field = target.dataset.confirmField as keyof ConfirmState;
      (state.confirm as unknown as Record<string, unknown>)[field] = target.value;
      if (field === "hashAlgo") {
        state.confirm.hashAlgo = target.value as ConfirmState["hashAlgo"];
        const hashInput = byId<HTMLInputElement>("confirm-hash-value");
        if (hashInput) hashInput.disabled = state.confirm.hashAlgo === "none";
      }
      return;
    }
    if (target instanceof HTMLInputElement) {
      if (target.type === "color" && target.dataset.action === "accent-custom") {
        void applyAccent(target.value);
        return;
      }
      if (target.dataset.setting && state.settingsDraft) {
        if (target.type === "color") {
          state.settingsDraft.accent = target.value;
          renderOverlay();
          return;
        }
        void applyDraftInput(target);
      }
    }
  });

  document.addEventListener("keydown", (event) => {
    const target = event.target as HTMLElement | null;
    const typing = target && (target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.tagName === "SELECT" || target.isContentEditable);
    const mod = isMac() ? event.metaKey : event.ctrlKey;
    if (mod && event.key.toLowerCase() === "n") {
      event.preventDefault();
      openAddDialog(state.clipboardPending || "");
      state.clipboardPending = null;
      return;
    }
    if (mod && event.key.toLowerCase() === "f") {
      event.preventDefault();
      if (state.screen !== "main") closeModal();
      byId<HTMLInputElement>("search-input")?.focus();
      return;
    }
    if (mod && event.key === ",") {
      event.preventDefault();
      openSettings("general");
      return;
    }
    if (event.key === "Escape") {
      if (state.ctxMenu) {
        state.ctxMenu = null;
        renderCtxMenu();
        return;
      }
      if (state.sidebarOpen) {
        state.sidebarOpen = false;
        byId("workspace")?.classList.remove("sidebar-open");
        return;
      }
      if (state.screen !== "main") {
        closeModal();
        return;
      }
      return;
    }
    if (typing) return;
    if (state.screen !== "main") return;
    if (event.key === " " || event.code === "Space") {
      event.preventDefault();
      const task = selectedTask();
      if (!task) return;
      void (isActive(task) || task.status === "queued" ? actPause(task) : actResume(task));
      return;
    }
    if (event.key === "Delete" || event.key === "Supr") {
      const task = selectedTask();
      if (!task) return;
      event.preventDefault();
      void actRemove(task);
      return;
    }
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      const tasks = visibleTasks();
      if (tasks.length === 0) return;
      event.preventDefault();
      const current = tasks.findIndex((task) => task.id === state.selectedId);
      const next = event.key === "ArrowDown" ? Math.min(tasks.length - 1, current + 1) : Math.max(0, current - 1);
      state.selectedId = tasks[next].id;
      refreshListRegion();
      refreshInspector();
      const toolbar = byId("toolbar");
      if (toolbar) toolbar.innerHTML = toolbarHtml();
    }
  });

  // Swipe on touch/pen rows: right = pause/resume, left = delete.
  let swipe: { id: string; startX: number; startY: number; dx: number; row: HTMLElement } | null = null;
  document.addEventListener("pointerdown", (event) => {
    if (event.pointerType === "mouse") return;
    const target = event.target as HTMLElement | null;
    const row = target?.closest<HTMLElement>(".row");
    if (!row?.dataset.id) return;
    swipe = { id: row.dataset.id, startX: event.clientX, startY: event.clientY, dx: 0, row };
  });
  document.addEventListener("pointermove", (event) => {
    if (!swipe) return;
    const dx = event.clientX - swipe.startX;
    const dy = event.clientY - swipe.startY;
    if (Math.abs(dy) > Math.abs(dx) + 8) {
      swipe = null;
      return;
    }
    swipe.dx = dx;
    const index = Number(swipe.row.dataset.index || 0);
    const base = index * ROW_H;
    swipe.row.style.transform = `translate(${dx.toFixed(1)}px, ${base}px)`;
    swipe.row.classList.toggle("swipe-right", dx > 24);
    swipe.row.classList.toggle("swipe-left", dx < -24);
  });
  document.addEventListener("pointerup", () => {
    if (!swipe) return;
    const { id, dx, row } = swipe;
    swipe = null;
    if (Math.abs(dx) < 64) {
      row.style.removeProperty("transform");
      row.classList.remove("swipe-right", "swipe-left");
      return;
    }
    const task = state.tasks.find((item) => item.id === id) || null;
    if (dx > 0) void (task && (isActive(task) || task.status === "queued") ? actPause(task) : actResume(task));
    else void actRemove(task);
  });

  // Trackpad horizontal gesture on the list.
  let lastHorizontal = 0;
  document.addEventListener(
    "wheel",
    (event) => {
      const target = event.target as HTMLElement | null;
      const row = target?.closest<HTMLElement>(".row");
      if (!row || Math.abs(event.deltaX) < 28 || Math.abs(event.deltaX) < Math.abs(event.deltaY) * 1.4) return;
      const now = Date.now();
      if (now - lastHorizontal < 900) return;
      lastHorizontal = now;
      const task = state.tasks.find((item) => item.id === row.dataset.id) || null;
      if (!task) return;
      if (event.deltaX > 0) void (isActive(task) || task.status === "queued" ? actPause(task) : actResume(task));
      else void actRemove(task);
    },
    { passive: true },
  );

  // Drag & drop: URLs and .torrent files.
  let dragDepth = 0;
  window.addEventListener("dragenter", (event) => {
    if (!event.dataTransfer) return;
    event.preventDefault();
    dragDepth += 1;
    setDropActive(true);
  });
  window.addEventListener("dragover", (event) => {
    event.preventDefault();
    if (event.dataTransfer) event.dataTransfer.dropEffect = "copy";
  });
  window.addEventListener("dragleave", () => {
    dragDepth = Math.max(0, dragDepth - 1);
    if (dragDepth === 0) setDropActive(false);
  });
  window.addEventListener("drop", (event) => {
    event.preventDefault();
    dragDepth = 0;
    setDropActive(false);
    const dt = event.dataTransfer;
    if (!dt) return;
    const uris = (dt.getData("text/uri-list") || "")
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter((line) => line && !line.startsWith("#"));
    const plain = dt.getData("text/plain").trim();
    const urls = uris.length > 0 ? uris : plain && /^(https?:|magnet:)/i.test(plain) ? [plain] : [];
    const paths: string[] = [];
    for (const file of Array.from(dt.files || [])) {
      const filePath = (file as File & { path?: string }).path;
      if (filePath && file.name.toLowerCase().endsWith(".torrent")) paths.push(filePath);
    }
    void handleDroppedUrls(urls, paths);
  });

  document.addEventListener(
    "scroll",
    (event) => {
      const target = event.target as HTMLElement | null;
      if (target?.id === "list-scroll") renderRowsWindow();
    },
    true,
  );

  window.addEventListener("resize", () => {
    state.ctxMenu = null;
    renderCtxMenu();
  });

  if (isTauriRuntime) {
    void import("@tauri-apps/api/webview")
      .then(async ({ getCurrentWebview }) => {
        await getCurrentWebview().onDragDropEvent((event) => {
          const payload = event.payload;
          if (payload.type === "enter" || payload.type === "over") {
            setDropActive(true);
          } else if (payload.type === "drop") {
            setDropActive(false);
            const torrents = (payload.paths || []).filter((filePath) => filePath.toLowerCase().endsWith(".torrent"));
            void handleDroppedUrls([], torrents);
          } else {
            setDropActive(false);
          }
        });
      })
      .catch(() => undefined);
  }
}

async function applyDraftInput(input: HTMLInputElement): Promise<void> {
  const draft = state.settingsDraft;
  if (!draft) return;
  const setting = input.dataset.setting || "";
  if (!setting) return;
  let value: unknown;
  if (input.type === "checkbox") value = input.checked;
  else if (input.type === "radio") {
    if (!input.checked) return;
    value = input.value;
  } else if (input.type === "number" || setting === "max_concurrent_downloads" || setting === "global_speed_limit_bps") value = Number(input.value) || 0;
  else value = input.value;
  setDotted(draft as unknown as Record<string, unknown>, setting, value);
  if (setting === "theme" || setting === "accent" || setting === "visual_effects") {
    // Live preview of appearance while the dialog is open.
    const previous = state.settings;
    state.settings = { ...draft };
    applyDocumentPrefs();
    state.settings = previous;
  }
}

/* --------------------------------------------------------- backend updates */

function scheduleTaskRender(): void {
  const now = Date.now();
  const interval = state.settings.visual_effects === "light" ? 250 : 100;
  const wait = Math.max(0, interval - (now - state.lastTasksEvent));
  state.lastTasksEvent = now;
  if (state.taskRenderTimer !== null) return;
  state.taskRenderTimer = window.setTimeout(() => {
    state.taskRenderTimer = null;
    applyTaskUpdates();
  }, wait);
}

function applyTaskUpdates(): void {
  if (state.tasks.length > 0 && !state.tasks.some((task) => task.id === state.selectedId)) {
    state.selectedId = state.tasks[0].id;
  }
  refreshSidebar();
  const toolbar = byId("toolbar");
  if (toolbar) toolbar.innerHTML = toolbarHtml();
  renderListRegion();
  refreshInspector();
  refreshStatusbar();
  if (state.screen === "progress") renderOverlay();
}

function throttleTasks(handler: (tasks: Task[]) => void): (payload: unknown) => void {
  let pending: Task[] | null = null;
  let timer: number | null = null;
  return (payload) => {
    const data = payload as { tasks?: Task[] } | null;
    if (!data || !Array.isArray(data.tasks)) return;
    pending = data.tasks;
    if (timer !== null) return;
    const interval = state.settings.visual_effects === "light" ? 250 : 100;
    timer = window.setTimeout(() => {
      timer = null;
      if (pending) handler(pending);
      pending = null;
    }, interval);
  };
}

async function subscribeEvents(): Promise<void> {
  const onTasks = throttleTasks((tasks) => {
    state.tasks = tasks;
    scheduleTaskRender();
  });
  await backend.on("ndm://tasks", (payload) => {
    const data = payload as { speed_limit_bps?: number };
    if (typeof data?.speed_limit_bps === "number") {
      state.settings = { ...state.settings, global_speed_limit_bps: data.speed_limit_bps };
      refreshStatusbar();
    }
    onTasks(payload);
  });
  await backend.on("ndm://connection", (payload) => {
    const data = payload as { connected?: boolean };
    state.connected = Boolean(data?.connected);
    refreshConnection();
  });
  await backend.on("ndm://confirms", (payload) => {
    const data = payload as { confirms?: ConfirmItem[] };
    const list = data?.confirms || [];
    if (list.length > 0 && state.screen === "main" && state.settings.confirm_browser_downloads) {
      openConfirmFromItem(list[0]);
    }
  });
  await backend.on("ndm://confirm", (payload) => {
    const data = payload as Partial<ConfirmItem> | null;
    if (!data || state.screen !== "main") return;
    const item: ConfirmItem = {
      confirm_id: String(data.confirm_id || ""),
      url: String(data.url || ""),
      final_url: data.final_url || null,
      filename: String(data.filename || "descarga"),
      dest_dir: String(data.dest_dir || state.boot.download_dir),
      category: data.category,
    };
    if (item.url) openConfirmFromItem(item);
  });
  await backend.on("ndm://theme", (payload) => {
    const data = payload as { dark?: boolean };
    state.boot.dark = Boolean(data?.dark);
    applyDocumentPrefs();
  });
  await backend.on("ndm://settings", (payload) => {
    const saved = payload as AppSettings;
    if (saved && typeof saved === "object") {
      state.settings = saved;
      state.boot.settings = saved;
      applyDocumentPrefs();
      refreshStatusbar();
    }
  });
  await backend.on("ndm://clipboard", (payload) => {
    const data = payload as { url?: string };
    if (!data?.url || !state.settings.monitor_clipboard) return;
    state.clipboardPending = data.url;
    toast("URL copiada detectada. Pulsa Ctrl+N para descargarla.", "info");
  });
  await backend.on("ndm://tray", (payload) => {
    const data = payload as { action?: string };
    switch (data?.action) {
      case "add":
        openAddDialog(state.clipboardPending || "");
        break;
      case "pause_all":
        void actPause(null);
        break;
      case "resume_all":
        void actResume(null);
        break;
      case "settings":
        openSettings("general");
        break;
      default:
        break;
    }
  });
  await backend.on("ndm://queue-completed", (payload) => {
    const data = payload as { action?: string };
    if (data?.action === "shutdown") openShutdown("shutdown", "Apagar equipo");
    else if (data?.action === "suspend") openShutdown("suspend", "Suspender sistema");
    else if (data?.action === "quit") openShutdown("quit", "Cerrar la aplicación");
  });
  await backend.on("ndm://error", (payload) => {
    const data = payload as { message?: string };
    if (data?.message) toast(data.message, "error");
  });
}

/* ------------------------------------------------------------------- query */

function applyQueryParams(): void {
  const query = new URLSearchParams(window.location.search);
  if (!backend.demo) return;
  const theme = query.get("theme") as ThemePref | null;
  if (theme === "dark" || theme === "light") {
    state.settings.theme = theme;
    state.boot.settings.theme = theme;
    if (theme === "dark") state.boot.dark = true;
    if (theme === "light") state.boot.dark = false;
  }
  if (query.get("empty") === "1") {
    state.tasks = [];
    state.selectedId = "";
  }
  const accent = query.get("accent");
  if (accent) state.settings.accent = accent;
  const effects = query.get("effects");
  if (effects === "translucent") state.boot.effects_active = true;
  const screen = query.get("screen") as Screen | null;
  if (!screen || screen === "main") return;
  state.screen = screen;
  if (screen === "confirm") {
    state.confirm = {
      confirmId: "",
      url: "https://releases.ubuntu.com/24.04/ubuntu-24.04.1-desktop-amd64.iso",
      finalUrl: "",
      filename: "ubuntu-24.04.1-desktop-amd64.iso",
      totalBytes: Math.round(4.5 * GiB),
      contentType: "application/octet-stream",
      resumable: true,
      htmlPage: false,
      category: "comprimido",
      destDir: "/home/user/Descargas/Comprimidos",
      hashAlgo: "none",
      hashValue: "",
      loading: false,
      kind: "Archivo",
    };
  } else if (screen === "progress") {
    state.progressFixture = true;
  } else if (screen === "settings") {
    const tab = query.get("tab") as SettingsTab | null;
    state.settingsTab = tab && ["general", "folders", "network", "browser", "advanced"].includes(tab) ? tab : "general";
    state.settingsDraft = structuredClone(state.settings);
  } else if (screen === "refresh") {
    state.refreshTaskId = "__fixture";
  } else if (screen === "shutdown") {
    const remaining = Math.max(1, Math.min(30, Number(query.get("remaining") || 28)));
    state.shutdown = { action: "shutdown", label: "Apagar equipo", remaining, total: 30, timer: null };
  }
}

/* -------------------------------------------------------------------- init */

async function init(): Promise<void> {
  try {
    state.boot = await backend.bootstrap();
  } catch (error) {
    toast(`No se pudo cargar la configuración: ${String(error)}`, "error");
  }
  state.settings = structuredClone(state.boot.settings);
  if (!state.settings.proxy_mode) state.settings.proxy_mode = "none";
  if (!state.settings.visual_effects) state.settings.visual_effects = "auto";
  if (!state.settings.accent) state.settings.accent = "electric";
  if (!state.settings.duplicate_policy) state.settings.duplicate_policy = "ask";
  if (backend.demo) {
    state.tasks = mockTasks();
    state.connected = true;
  }
  state.selectedId = state.tasks[0]?.id || "";
  applyQueryParams();
  applyDocumentPrefs();
  renderShell();
  bindEvents();
  renderCtxMenu();
  void subscribeEvents();
  if (backend.demo && state.screen === "settings" && state.settingsTab === "advanced") {
    state.sidecars = await backend.sidecarsStatus().catch(() => null);
    renderOverlay();
  }
  if (state.screen === "shutdown" && state.shutdown) startShutdownTimer();
  if (backend.demo && state.screen === "main" && state.tasks.length > 0) {
    // Small ambient motion in the browser demo: live speed tick for the selected download.
    window.setInterval(() => {
      if (!backend.demo || state.screen !== "main" || document.hidden) return;
      const task = state.tasks.find((item) => item.id === "t-ubuntu");
      if (!task || task.status !== "downloading") return;
      const wobble = 0.94 + Math.random() * 0.12;
      task.speed_bps = Math.max(1, Math.round(13.5 * 1024 * 1024 * wobble));
      task.downloaded_bytes = Math.min(task.total_bytes, task.downloaded_bytes + 64 * 1024);
      refreshListRegion();
      refreshInspector();
      refreshStatusbar();
    }, 1000);
  }
  void mockBackend;
  void mockConfirm;
  void mockTasks;
  void basename;
}

void init();

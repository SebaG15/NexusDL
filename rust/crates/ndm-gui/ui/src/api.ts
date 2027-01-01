import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import {
  defaultSettings,
  mockBootstrap,
  mockConfirm,
  mockProgressTask,
  mockSidecars,
  mockTasks,
  MiB,
  GiB,
} from "./mock";
import type {
  AppSettings,
  Bootstrap,
  ConfirmItem,
  ProbeResult,
  SidecarsResponse,
  Task,
} from "./types";
import { categoryFromFilename } from "./format";

export const isTauriRuntime =
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in (window as unknown as Record<string, unknown>);

type EventHandler = (payload: unknown) => void;

export interface Backend {
  readonly demo: boolean;
  bootstrap(): Promise<Bootstrap>;
  saveSettings(settings: AppSettings): Promise<AppSettings>;
  taskAdd(args: Record<string, unknown>): Promise<unknown>;
  taskPause(id: string): Promise<unknown>;
  taskResume(id: string): Promise<unknown>;
  taskCancel(id: string): Promise<unknown>;
  taskRetry(id: string): Promise<unknown>;
  taskRemove(id: string, deleteFile?: boolean): Promise<unknown>;
  taskClearCompleted(): Promise<unknown>;
  refreshSource(taskId: string, url: string, cookies?: string, headers?: string): Promise<unknown>;
  probeUrl(url: string, filename?: string, finalUrl?: string): Promise<ProbeResult>;
  confirmResolve(confirmId: string, action: string, filename?: string, destDir?: string, expectedHash?: string): Promise<unknown>;
  confirmCancel(confirmId: string): Promise<unknown>;
  speedLimitSet(bps: number): Promise<unknown>;
  sidecarsStatus(): Promise<SidecarsResponse>;
  pickFolder(initial?: string, title?: string): Promise<string | null>;
  openPath(path: string, reveal?: boolean): Promise<unknown>;
  openUrl(url: string): Promise<unknown>;
  copyText(text: string): Promise<unknown>;
  windowMinimize(): Promise<unknown>;
  windowToggleMaximize(): Promise<unknown>;
  windowClose(): Promise<unknown>;
  quitApp(): Promise<unknown>;
  installBrowserHosts(): Promise<unknown>;
  removeBrowserHosts(): Promise<unknown>;
  systemPower(action: string): Promise<unknown>;
  validateProxy(mode: string, url: string): Promise<string | null>;
  on(event: string, handler: EventHandler): Promise<UnlistenFn>;
  mockTasks(): Task[];
  mockProgressTask(): Task;
  mockConfirms(): ConfirmItem[];
}

class TauriBackend implements Backend {
  readonly demo = false;
  async bootstrap(): Promise<Bootstrap> {
    return invoke<Bootstrap>("get_bootstrap");
  }
  async saveSettings(settings: AppSettings): Promise<AppSettings> {
    return invoke<AppSettings>("save_settings", { settings });
  }
  taskAdd(args: Record<string, unknown>) {
    return invoke("task_add", args);
  }
  taskPause(id: string) {
    return invoke("task_pause", { taskId: id });
  }
  taskResume(id: string) {
    return invoke("task_resume", { taskId: id });
  }
  taskCancel(id: string) {
    return invoke("task_cancel", { taskId: id });
  }
  taskRetry(id: string) {
    return invoke("task_retry", { taskId: id });
  }
  taskRemove(id: string, deleteFile = false) {
    return invoke("task_remove", { taskId: id, deleteFile });
  }
  taskClearCompleted() {
    return invoke("task_clear_completed");
  }
  refreshSource(taskId: string, url: string, cookies?: string, headers?: string) {
    return invoke("task_refresh_source", { taskId, url, cookies: cookies || null, headers: headers || null });
  }
  async probeUrl(url: string, filename?: string, finalUrl?: string): Promise<ProbeResult> {
    return invoke<ProbeResult>("probe_url", {
      url,
      filename: filename || null,
      finalUrl: finalUrl || null,
    });
  }
  confirmResolve(confirmId: string, action: string, filename?: string, destDir?: string, expectedHash?: string) {
    return invoke("confirm_resolve", {
      confirmId,
      action,
      filename: filename || null,
      destDir: destDir || null,
      expectedHash: expectedHash || null,
    });
  }
  confirmCancel(confirmId: string) {
    return invoke("confirm_cancel", { confirmId });
  }
  speedLimitSet(bps: number) {
    return invoke("speed_limit_set", { bytesPerSec: bps });
  }
  async sidecarsStatus(): Promise<SidecarsResponse> {
    return invoke<SidecarsResponse>("sidecars_status");
  }
  pickFolder(initial?: string, title?: string) {
    return invoke<string | null>("pick_folder", { initial: initial || null, title: title || null });
  }
  openPath(path: string, reveal = false) {
    return invoke("open_path", { path, reveal });
  }
  openUrl(url: string) {
    return invoke("open_url", { url });
  }
  copyText(text: string) {
    return invoke("copy_text", { text });
  }
  windowMinimize() {
    return invoke("window_minimize");
  }
  windowToggleMaximize() {
    return invoke("window_toggle_maximize");
  }
  windowClose() {
    return invoke("window_close");
  }
  quitApp() {
    return invoke("quit_app");
  }
  installBrowserHosts() {
    return invoke("install_browser_hosts");
  }
  removeBrowserHosts() {
    return invoke("remove_browser_hosts");
  }
  systemPower(action: string) {
    return invoke("system_power", { action });
  }
  async validateProxy(mode: string, url: string): Promise<string | null> {
    return invoke<string | null>("validate_proxy", { mode, url });
  }
  on(event: string, handler: EventHandler) {
    return listen(event, (e) => handler(e.payload));
  }
  mockTasks(): Task[] {
    return [];
  }
  mockProgressTask(): Task {
    return mockProgressTask();
  }
  mockConfirms(): ConfirmItem[] {
    return [];
  }
}

class MockBackend implements Backend {
  readonly demo = true;
  boot: Bootstrap = mockBootstrap();
  tasks: Task[] = mockTasks();
  confirms: ConfirmItem[] = [mockConfirm()];
  settings: AppSettings = defaultSettings();
  listeners = new Map<string, Set<EventHandler>>();
  sidecars: SidecarsResponse = mockSidecars();
  onProgressClick = false;

  emit(event: string, payload: unknown) {
    this.listeners.get(event)?.forEach((handler) => handler(payload));
  }
  async on(event: string, handler: EventHandler): Promise<UnlistenFn> {
    const set = this.listeners.get(event) || new Set<EventHandler>();
    set.add(handler);
    this.listeners.set(event, set);
    return () => set.delete(handler);
  }
  async bootstrap(): Promise<Bootstrap> {
    return { ...this.boot, settings: { ...this.settings } };
  }
  async saveSettings(settings: AppSettings): Promise<AppSettings> {
    this.settings = { ...settings };
    this.boot = { ...this.boot, settings: { ...settings } };
    return { ...settings };
  }
  async taskAdd(args: Record<string, unknown>) {
    const url = String(args.url || "");
    const filename = String(args.filename || url.split("/").pop() || "descarga.bin");
    const id = `t-${Date.now().toString(36)}`;
    this.tasks.push({
      id,
      task_id: id,
      url,
      filename,
      dest_dir: String(args.destDir || this.settings.default_dir || "/home/user/Descargas"),
      category: categoryFromFilename(filename),
      status: args.paused ? "paused" : "downloading",
      total_bytes: Math.round(4.5 * GiB),
      downloaded_bytes: 0,
      speed_bps: args.paused ? 0 : Math.round(8 * MiB),
      eta_secs: 300,
      active_connections: 8,
      segments: [],
    });
    return { ok: true, task_id: id };
  }
  private find(id: string) {
    return this.tasks.find((task) => task.id === id);
  }
  async taskPause(id: string) {
    const task = this.find(id);
    if (task) {
      task.status = "paused";
      task.speed_bps = 0;
    }
    return { ok: true };
  }
  async taskResume(id: string) {
    const task = this.find(id);
    if (task) {
      task.status = "downloading";
      task.speed_bps = Math.round(6 * MiB);
    }
    return { ok: true };
  }
  async taskCancel(id: string) {
    const task = this.find(id);
    if (task) task.status = "cancelled";
    return { ok: true };
  }
  async taskRetry(id: string) {
    const task = this.find(id);
    if (task) task.status = "downloading";
    return { ok: true };
  }
  async taskRemove(id: string) {
    this.tasks = this.tasks.filter((task) => task.id !== id);
    return { ok: true };
  }
  async taskClearCompleted() {
    this.tasks = this.tasks.filter((task) => task.status !== "completed");
    return { ok: true };
  }
  async refreshSource(taskId: string, url: string) {
    const task = this.find(taskId);
    if (task) {
      task.url = url;
      task.status = "downloading";
      task.error = null;
    }
    return { ok: true };
  }
  async probeUrl(url: string): Promise<ProbeResult> {
    await new Promise((resolve) => setTimeout(resolve, 120));
    const lower = url.toLowerCase();
    if (lower.includes("mediafire") || lower.includes("pagina.html")) {
      return {
        ok: true,
        url,
        filename: "pagina.html",
        html_page: true,
        content_type: "text/html",
        final_url: url,
        category: "otros",
        suggested_dir: "/home/user/Descargas/Otros",
      };
    }
    const clean = url.split("?")[0];
    const filename = decodeURIComponent(clean.split("/").pop() || "descarga.bin");
    return {
      ok: true,
      url,
      final_url: url,
      filename,
      total_bytes: Math.round(4.5 * GiB),
      content_type: "application/octet-stream",
      resumable: true,
      html_page: false,
      category: categoryFromFilename(filename),
      suggested_dir: `/home/user/Descargas/${categoryFromFilename(filename)}`,
    };
  }
  async confirmResolve(confirmId: string, action: string, filename?: string, destDir?: string) {
    const entry = this.confirms.find((item) => item.confirm_id === confirmId);
    this.confirms = this.confirms.filter((item) => item.confirm_id !== confirmId);
    if (action === "cancel" || !entry) return { ok: true };
    return this.taskAdd({
      url: entry.url,
      filename: filename || entry.filename,
      destDir: destDir || entry.dest_dir,
      paused: action === "later",
    });
  }
  async confirmCancel(confirmId: string) {
    this.confirms = this.confirms.filter((item) => item.confirm_id !== confirmId);
    return { ok: true };
  }
  async speedLimitSet() {
    return { ok: true };
  }
  async sidecarsStatus(): Promise<SidecarsResponse> {
    return this.sidecars;
  }
  async pickFolder(initial?: string): Promise<string | null> {
    return initial || "/home/user/Descargas";
  }
  async openPath() {
    /* demo: no OS call */
  }
  async openUrl() {
    /* demo: no OS call */
  }
  async copyText(text: string) {
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      /* demo */
    }
  }
  async windowMinimize() {}
  async windowToggleMaximize() {}
  async windowClose() {}
  async quitApp() {}
  async installBrowserHosts() {
    this.boot.extension_registered = true;
    return { ok: true, installed: 11 };
  }
  async removeBrowserHosts() {
    this.boot.extension_registered = false;
    return { ok: true, removed: 11 };
  }
  async systemPower() {
    return { ok: true };
  }
  async validateProxy(_mode: string, url: string) {
    return url.trim() ? url : "";
  }
  mockTasks(): Task[] {
    return this.tasks;
  }
  mockProgressTask(): Task {
    return mockProgressTask();
  }
  mockConfirms(): ConfirmItem[] {
    return this.confirms;
  }
}

let cached: Backend | null = null;

export function getBackend(): Backend {
  if (!cached) {
    cached = isTauriRuntime ? new TauriBackend() : new MockBackend();
  }
  return cached as Backend;
}

export function mockBackend(): MockBackend {
  return getBackend() as MockBackend;
}

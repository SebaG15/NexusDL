export type ThemePref = "system" | "light" | "dark";
export type AccentKey = "electric" | "cyan" | "indigo" | "custom";
export type ProxyMode = "none" | "system" | "http" | "socks5";
export type VisualEffects = "auto" | "full" | "light";
export type QueueDoneAction = "none" | "quit" | "suspend" | "shutdown";

export interface AppSettings {
  theme: ThemePref;
  default_dir: string | null;
  temp_dir: string | null;
  category_dirs: Record<string, string>;
  confirm_browser_downloads: boolean;
  open_progress_automatically: boolean;
  launch_gui_on_confirm: boolean;
  remember_category_folder: boolean;
  duplicate_policy: "ask" | "rename" | "overwrite";
  start_with_system: boolean;
  monitor_clipboard: boolean;
  global_speed_limit_bps: number;
  max_concurrent_downloads: number;
  queue_done_action: QueueDoneAction;
  daemon_host: string;
  daemon_port: number;
  proxy_mode: ProxyMode;
  proxy_url: string;
  visual_effects: VisualEffects;
  accent: string;
}

export interface Segment {
  start: number;
  end: number;
  downloaded: number;
  speed_bps?: number;
  connections?: number;
}

export interface Task {
  id: string;
  task_id?: string;
  url: string;
  final_url?: string | null;
  filename: string;
  dest_dir: string;
  category: string;
  kind_label?: string;
  status: string;
  total_bytes: number;
  downloaded_bytes: number;
  speed_bps: number;
  eta_secs: number | null;
  active_connections?: number;
  segments?: Segment[];
  error?: string | null;
}

export interface Bootstrap {
  name: string;
  version: string;
  settings: AppSettings;
  data_dir: string;
  download_dir: string;
  portable: boolean;
  disk_free_bytes: number;
  chromium_extension_id: string;
  firefox_gecko_id: string;
  host_name: string;
  extension_registered: boolean;
  dark: boolean;
  effects_active: boolean;
  low_memory: boolean;
  platform: string;
  version_label: string;
}

export interface ConfirmItem {
  confirm_id: string;
  url: string;
  final_url?: string | null;
  filename: string;
  dest_dir: string;
  category?: string;
}

export interface ProbeResult {
  ok: boolean;
  url?: string;
  final_url?: string | null;
  filename?: string;
  total_bytes?: number | null;
  content_type?: string | null;
  resumable?: boolean;
  html_page?: boolean;
  category?: string;
  suggested_dir?: string;
  error?: string;
  code?: string;
}

export interface Sidecar {
  name: string;
  available: boolean;
  found?: boolean;
  version?: string | null;
  origin?: string | null;
  path?: string | null;
}

export interface SidecarsResponse {
  sidecars: Sidecar[];
  user_dir?: string;
  bundled_dir?: string;
}

export type Screen = "main" | "confirm" | "progress" | "settings" | "refresh" | "shutdown";
export type SettingsTab = "general" | "folders" | "network" | "browser" | "advanced";

export interface SpeedSample {
  t: number;
  bps: number;
}

export const DEFAULT_SETTINGS: AppSettings = {
  theme: "system",
  default_dir: null,
  temp_dir: null,
  category_dirs: {},
  confirm_browser_downloads: true,
  open_progress_automatically: true,
  launch_gui_on_confirm: true,
  remember_category_folder: true,
  duplicate_policy: "ask",
  start_with_system: false,
  monitor_clipboard: false,
  global_speed_limit_bps: 0,
  max_concurrent_downloads: 4,
  queue_done_action: "none",
  daemon_host: "127.0.0.1",
  daemon_port: 6810,
  proxy_mode: "none",
  proxy_url: "",
  visual_effects: "auto",
  accent: "electric",
};

// Capturas reales de la UI (mock backend) y de la extensión con Playwright/Chromium.
// Uso local: node scripts/screenshots.mjs  (requiere playwright instalado y visible para require)
import { createRequire } from "node:module";
import { createServer } from "node:http";
import { mkdir, readFile, rm } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outDir = process.env.NDM_SHOT_DIR || path.join(root, ".shots");
const uiDist = path.join(root, "rust/crates/ndm-gui/ui/dist");
const extDist = path.join(root, "extension/dist/chromium");

const MIME = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".json": "application/json",
};

function staticServer(dir) {
  return new Promise((resolve) => {
    const server = createServer(async (req, res) => {
      try {
        const url = new URL(req.url || "/", "http://127.0.0.1");
        let rel = decodeURIComponent(url.pathname);
        if (rel.endsWith("/")) rel += "index.html";
        const file = path.join(dir, path.normalize(rel).replace(/^(\.\.[/\\])+/, ""));
        if (!file.startsWith(dir)) {
          res.writeHead(403).end();
          return;
        }
        const body = await readFile(file);
        res.writeHead(200, { "Content-Type": MIME[path.extname(file)] || "application/octet-stream" });
        res.end(body);
      } catch {
        res.writeHead(404, { "Content-Type": "text/plain" });
        res.end("not found");
      }
    });
    server.listen(0, "127.0.0.1", () => resolve({ server, port: server.address().port }));
  });
}

const UI_SHOTS = [
  ["main_tasks_1280x720.png", "?screen=main&theme=dark", 1280, 720],
  ["main_tasks_1024x560.png", "?screen=main&theme=dark", 1024, 560],
  ["main_tasks_640x420.png", "?screen=main&theme=dark", 640, 420],
  ["main_empty_light.png", "?screen=main&empty=1&theme=light", 1280, 720],
  ["confirm_download.png", "?screen=confirm&theme=dark", 1280, 720],
  ["progress_dialog.png", "?screen=progress&theme=dark", 1280, 720],
  ["settings_general.png", "?screen=settings&tab=general&theme=dark", 1280, 720],
  ["settings_network.png", "?screen=settings&tab=network&theme=dark", 1280, 720],
  ["settings_browser.png", "?screen=settings&tab=browser&theme=dark", 1280, 720],
  ["settings_advanced.png", "?screen=settings&tab=advanced&theme=dark", 1280, 720],
  ["refresh_link.png", "?screen=refresh&theme=dark", 1280, 720],
  ["shutdown_dialog.png", "?screen=shutdown&remaining=28&theme=dark", 1280, 720],
];

const POPUP_MOCK = () => {
  const state = {
    connected: true,
    connection: { state: "connected", message: "Conectado", extensionId: "mfkkeoegfmljkgjdmcfgalogffadmheo" },
    settings: {
      interceptEnabled: true,
      floatingButtonEnabled: true,
      minFileSizeBytes: 0,
      interceptExtensions: ["zip", "rar", "7z", "iso", "mp4", "mkv", "mp3", "pdf"],
      excludedDomains: [],
    },
    media: [
      { url: "https://cdn.media.example.net/pelicula-4k.mp4", mimeType: "video/mp4", isStream: false, manifestUrl: null, filename: "pelicula-4k.mp4", tabId: 1, tabUrl: "https://media.example.net/ver", tabTitle: "Media", referrer: null, headers: {}, sizeBytes: 2147483648, detectedAt: Date.now() },
      { url: "https://cdn.media.example.net/stream/master.m3u8", mimeType: "application/vnd.apple.mpegurl", isStream: true, manifestUrl: "https://cdn.media.example.net/stream/master.m3u8", filename: "stream-master.m3u8", tabId: 1, tabUrl: "https://media.example.net/ver", tabTitle: "Media", referrer: null, headers: {}, sizeBytes: null, detectedAt: Date.now() },
      { url: "https://cdn.media.example.net/tema.mp3", mimeType: "audio/mpeg", isStream: false, manifestUrl: null, filename: "tema.mp3", tabId: 1, tabUrl: "https://media.example.net/ver", tabTitle: "Media", referrer: null, headers: {}, sizeBytes: 9437184, detectedAt: Date.now() },
    ],
    tabId: 1,
  };
  const tasks = [
    { id: "t1", filename: "ubuntu-24.04.1-desktop-amd64.iso", status: "downloading", downloaded_bytes: 3113850880, total_bytes: 4831838208, speed_bps: 14155776 },
    { id: "t2", filename: "documental-espacio-4k.mp4", status: "paused", downloaded_bytes: 311385293, total_bytes: 1073741824, speed_bps: 0 },
  ];
  window.chrome = {
    runtime: {
      id: "mfkkeoegfmljkgjdmcfgalogffadmheo",
      sendMessage: async (msg) => {
        if (msg && msg.type === "get-state") return state;
        if (msg && msg.type === "get-queue") return { ok: true, tasks };
        return { ok: true };
      },
      sendNativeMessage: async () => ({ ok: true }),
      onMessage: { addListener() {} },
      onInstalled: { addListener() {} },
    },
    tabs: {
      query: async () => [{ id: 1, url: "https://media.example.net/ver", title: "Media" }],
      get: async () => ({ id: 1, url: "https://media.example.net/ver", title: "Media" }),
      sendMessage: async () => ({ urls: [] }),
      onRemoved: { addListener() {} },
    },
    downloads: { onCreated: { addListener() {} }, cancel: async () => {}, erase: async () => [] },
    cookies: { getAll: async () => [] },
    webRequest: { onBeforeSendHeaders: { addListener() {} }, onHeadersReceived: { addListener() {} } },
    contextMenus: { removeAll: async () => {}, create() {}, onClicked: { addListener() {} } },
    storage: { local: { get: async () => ({}), set: async () => {} } },
    action: { setBadgeText: async () => {}, setBadgeBackgroundColor: async () => {} },
  };
};

async function main() {
  await rm(outDir, { recursive: true, force: true });
  await mkdir(outDir, { recursive: true });

  const ui = await staticServer(uiDist);
  const ext = await staticServer(extDist);
  const browser = await chromium.launch();
  const errors = [];
  const failures = [];

  for (const [file, query, width, height] of UI_SHOTS) {
    const context = await browser.newContext({ viewport: { width, height }, deviceScaleFactor: 1 });
    const page = await context.newPage();
    page.on("pageerror", (err) => errors.push(`${file}: ${err}`));
    page.on("console", (msg) => { if (msg.type() === "error") errors.push(`${file}: ${msg.text()}`); });
    await page.goto(`http://127.0.0.1:${ui.port}/${query}`, { waitUntil: "load", timeout: 30000 });
    await page.waitForTimeout(600);
    await page.screenshot({ path: path.join(outDir, file) });
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth + 1);
    if (overflow) failures.push(`${file}: desborde horizontal`);
    await context.close();
  }

  {
    const context = await browser.newContext({ viewport: { width: 380, height: 720 }, deviceScaleFactor: 1, colorScheme: "dark" });
    const page = await context.newPage();
    page.on("pageerror", (err) => errors.push(`extension_popup.png: ${err}`));
    page.on("console", (msg) => { if (msg.type() === "error") errors.push(`extension_popup.png: ${msg.text()}`); });
    await page.addInitScript(POPUP_MOCK);
    await page.goto(`http://127.0.0.1:${ext.port}/popup/popup.html`, { waitUntil: "load", timeout: 30000 });
    await page.waitForTimeout(500);
    await page.screenshot({ path: path.join(outDir, "extension_popup.png"), fullPage: true });
    await context.close();
  }

  await browser.close();
  ui.server.close();
  ext.server.close();

  if (errors.length) {
    console.error("Errores de consola:\n" + errors.join("\n"));
    process.exitCode = 1;
  }
  if (failures.length) {
    console.error("Desbordes:\n" + failures.join("\n"));
    process.exitCode = 1;
  }
  console.log(`Capturas generadas en ${outDir}: ${UI_SHOTS.length + 1} archivos`);
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});

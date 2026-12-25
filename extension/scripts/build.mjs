import { cp, mkdir, rm } from "node:fs/promises";
import path from "node:path";
import { build } from "esbuild";
import { generateIcons } from "./generate-icons.mjs";

const root = process.cwd();
const iconsDir = path.join(root, "icons");

async function buildTarget(target, manifestFile) {
  const outDir = path.join(root, "dist", target);
  await rm(outDir, { recursive: true, force: true });
  await mkdir(path.join(outDir, "popup"), { recursive: true });
  await mkdir(path.join(outDir, "icons"), { recursive: true });

  await build({
    entryPoints: {
      background: path.join(root, "src/background.ts"),
      "popup/popup": path.join(root, "src/popup/popup.ts"),
    },
    bundle: true,
    outdir: outDir,
    format: "esm",
    platform: "browser",
    target: ["chrome114", "firefox115", "safari16"],
    minify: true,
    sourcemap: false,
    logLevel: "info",
  });

  await build({
    entryPoints: {
      content: path.join(root, "src/content.ts"),
    },
    bundle: true,
    outdir: outDir,
    format: "iife",
    platform: "browser",
    target: ["chrome114", "firefox115", "safari16"],
    minify: true,
    sourcemap: false,
    logLevel: "info",
  });

  await cp(path.join(root, manifestFile), path.join(outDir, "manifest.json"));
  await cp(path.join(root, "src/popup/popup.html"), path.join(outDir, "popup/popup.html"));
  await cp(path.join(root, "src/popup/popup.css"), path.join(outDir, "popup/popup.css"));
  await cp(iconsDir, path.join(outDir, "icons"), { recursive: true });
}

await generateIcons(iconsDir);
await buildTarget("chromium", "manifest.chromium.json");
await buildTarget("firefox", "manifest.firefox.json");
console.log("Built dist/chromium and dist/firefox successfully.");

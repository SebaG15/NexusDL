import { execFileSync, spawnSync } from "node:child_process";
import { cp, mkdir, readdir, readFile, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { build, transform } from "esbuild";
import { zipSync } from "fflate";

const root = process.cwd();
const iconsDir = path.join(root, "icons");

async function collectFiles(dir, base = dir) {
  const entries = await readdir(dir, { withFileTypes: true });
  const files = [];
  for (const entry of entries) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      files.push(...(await collectFiles(full, base)));
    } else if (entry.isFile()) {
      const rel = path.relative(base, full).split(path.sep).join("/");
      files.push([rel, new Uint8Array(await readFile(full))]);
    }
  }
  return files;
}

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
  const rawHtml = await readFile(path.join(root, "src/popup/popup.html"), "utf8");
  const minHtml = rawHtml.replace(/<!--[\s\S]*?-->/g, "").replace(/\n\s+/g, "\n").replace(/>\s+</g, "><");
  await writeFile(path.join(outDir, "popup/popup.html"), minHtml);
  const rawCss = await readFile(path.join(root, "src/popup/popup.css"), "utf8");
  const cssOut = await transform(rawCss, { loader: "css", minify: true, target: ["chrome114", "firefox115", "safari16"] });
  await writeFile(path.join(outDir, "popup/popup.css"), cssOut.code);
  await cp(iconsDir, path.join(outDir, "icons"), { recursive: true });

  const files = await collectFiles(outDir);
  const zipped = zipSync(Object.fromEntries(files), { level: 9 });
  const zipPath = path.join(root, "dist", `ndm-ext-${target}.zip`);
  await writeFile(zipPath, zipped);
  console.log(`Packaged ${path.relative(root, zipPath)} (${zipped.length} bytes)`);
}

const masterGenerator = path.resolve(root, "..", "scripts", "generate_app_icons.mjs");
const hasRsvg = spawnSync("rsvg-convert", ["--version"]).status === 0;
if (hasRsvg && process.env.NDM_SKIP_ICONS !== "1") {
  execFileSync(process.execPath, [masterGenerator], { stdio: "inherit" });
}
await buildTarget("chromium", "manifest.chromium.json");
await buildTarget("firefox", "manifest.firefox.json");
console.log("Built dist/chromium, dist/firefox and ndm-ext-*.zip successfully.");

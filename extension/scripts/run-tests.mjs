import { mkdir, rm } from "node:fs/promises";
import { spawnSync } from "node:child_process";
import path from "node:path";
import { build } from "esbuild";

const root = process.cwd();
const outDir = path.join(root, ".test-dist");
await rm(outDir, { recursive: true, force: true });
await mkdir(outDir, { recursive: true });

try {
  await build({
    entryPoints: [path.join(root, "tests/extension.test.ts")],
    bundle: true,
    platform: "node",
    format: "esm",
    target: ["node22"],
    outfile: path.join(outDir, "extension.test.mjs"),
    logLevel: "silent",
  });

  const result = spawnSync(process.execPath, ["--test", path.join(outDir, "extension.test.mjs")], {
    stdio: "inherit",
  });
  if (result.status !== 0) {
    process.exit(result.status ?? 1);
  }
} finally {
  await rm(outDir, { recursive: true, force: true });
}

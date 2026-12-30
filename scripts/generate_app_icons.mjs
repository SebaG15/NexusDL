#!/usr/bin/env node
/**
 * Master icon generator for Nexus Download Manager (nexusdm).
 *
 * Reads `assets/app-icon.svg` and generates:
 *   - assets/icons/icon-{16,32,48,64,128,256,512}.png
 *   - assets/icons/nexusdm.ico   (Windows multi-size PNG-in-ICO)
 *   - assets/icons/nexusdm.icns  (macOS multi-size ICNS)
 *   - rust/extension/icons/icon.svg
 *   - rust/extension/icons/icon-{16,32,48,128}.png
 *
 * Uses `rsvg-convert` (librsvg2-bin) when available so replacing
 * `assets/app-icon.svg` renders any arbitrary SVG faithfully.
 * Falls back to a pure-Node supersampled geometric renderer matching
 * the default master icon (zero external npm dependencies).
 */

import { execFileSync } from "node:child_process";
import { copyFile, mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { deflateSync } from "node:zlib";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "..");
const masterSvg = path.join(repoRoot, "assets", "app-icon.svg");
const iconsDir = path.join(repoRoot, "assets", "icons");
const extIconsDir = path.join(repoRoot, "rust", "extension", "icons");

const ALL_SIZES = [16, 32, 48, 64, 128, 256, 512];
const EXT_SIZES = [16, 32, 48, 128];
const ICO_SIZES = [16, 32, 48, 64, 256];

const ICNS_TYPES = [
  [16, "icp4"],
  [32, "icp5"],
  [64, "icp6"],
  [128, "ic07"],
  [256, "ic08"],
  [512, "ic09"],
];

function hasCommand(cmd) {
  try {
    execFileSync("which", [cmd], { stdio: "ignore" });
    return true;
  } catch {
    return false;
  }
}

function crc32(buf) {
  let crc = 0xffffffff;
  for (let i = 0; i < buf.length; i++) {
    crc ^= buf[i];
    for (let j = 0; j < 8; j++) {
      const mask = -(crc & 1);
      crc = (crc >>> 1) ^ (0xedb88320 & mask);
    }
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const typeBuf = Buffer.from(type, "ascii");
  const lenBuf = Buffer.alloc(4);
  lenBuf.writeUInt32BE(data.length, 0);
  const crcBuf = Buffer.alloc(4);
  crcBuf.writeUInt32BE(crc32(Buffer.concat([typeBuf, data])), 0);
  return Buffer.concat([lenBuf, typeBuf, data, crcBuf]);
}

function insideRoundedRect(x, y, x0, y0, x1, y1, r) {
  if (x < x0 || x > x1 || y < y0 || y > y1) return false;
  const cx = x < x0 + r ? x0 + r : x > x1 - r ? x1 - r : x;
  const cy = y < y0 + r ? y0 + r : y > y1 - r ? y1 - r : y;
  return (x - cx) * (x - cx) + (y - cy) * (y - cy) <= r * r;
}

function distToSegment(px, py, x1, y1, x2, y2) {
  const dx = x2 - x1;
  const dy = y2 - y1;
  const len2 = dx * dx + dy * dy;
  let t = len2 === 0 ? 0 : ((px - x1) * dx + (py - y1) * dy) / len2;
  t = Math.max(0, Math.min(1, t));
  return Math.hypot(px - (x1 + t * dx), py - (y1 + t * dy));
}

function blendPixel(dst, src, alpha) {
  const a = alpha * (src[3] / 255);
  const inv = 1 - a;
  const outA = a + (dst[3] / 255) * inv;
  if (outA <= 0) return [0, 0, 0, 0];
  return [
    (src[0] * a + dst[0] * (dst[3] / 255) * inv) / outA,
    (src[1] * a + dst[1] * (dst[3] / 255) * inv) / outA,
    (src[2] * a + dst[2] * (dst[3] / 255) * inv) / outA,
    outA * 255,
  ];
}

function sampleDefaultIcon(ux, uy) {
  // Coordinates in 256x256 viewBox
  const x = ux * 256;
  const y = uy * 256;
  let c = [0, 0, 0, 0];
  if (insideRoundedRect(x, y, 8, 8, 248, 248, 52)) {
    c = [0x14, 0x19, 0x23, 0xff];
    const outer = insideRoundedRect(x, y, 11, 11, 245, 245, 49);
    const inner = insideRoundedRect(x, y, 17, 17, 239, 239, 43);
    if (outer && !inner) {
      c = blendPixel(c, [0x25, 0x63, 0xeb, 0xff], 0.35);
    }
  }
  const dShaft = distToSegment(x, y, 128, 58, 128, 146);
  const dLeft = distToSegment(x, y, 84, 108, 128, 152);
  const dRight = distToSegment(x, y, 128, 152, 172, 108);
  const dTray = distToSegment(x, y, 72, 192, 184, 192);
  if (dShaft <= 13) c = blendPixel(c, [0x3b, 0x82, 0xf6, 0xff], 1);
  if (Math.min(dLeft, dRight) <= 13) c = blendPixel(c, [0x60, 0xa5, 0xfa, 0xff], 1);
  if (dTray <= 11) c = blendPixel(c, [0xe2, 0xe8, 0xf0, 0xff], 1);
  return c;
}

function renderFallbackPng(size) {
  const ss = size <= 64 ? 4 : 2;
  const raw = Buffer.alloc((size * 4 + 1) * size);
  const inv = 1 / (ss * ss);
  for (let y = 0; y < size; y++) {
    const rowStart = y * (size * 4 + 1);
    raw[rowStart] = 0;
    for (let x = 0; x < size; x++) {
      let r = 0, g = 0, b = 0, a = 0;
      for (let sy = 0; sy < ss; sy++) {
        for (let sx = 0; sx < ss; sx++) {
          const px = sampleDefaultIcon(
            (x + (sx + 0.5) / ss) / size,
            (y + (sy + 0.5) / ss) / size,
          );
          const pa = px[3] / 255;
          r += px[0] * pa;
          g += px[1] * pa;
          b += px[2] * pa;
          a += pa;
        }
      }
      const outA = a * inv;
      const offset = rowStart + 1 + x * 4;
      if (outA > 0) {
        raw[offset] = Math.round((r * inv) / outA);
        raw[offset + 1] = Math.round((g * inv) / outA);
        raw[offset + 2] = Math.round((b * inv) / outA);
        raw[offset + 3] = Math.round(outA * 255);
      }
    }
  }
  const signature = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(size, 0);
  ihdr.writeUInt32BE(size, 4);
  ihdr[8] = 8;
  ihdr[9] = 6;
  return Buffer.concat([
    signature,
    pngChunk("IHDR", ihdr),
    pngChunk("IDAT", deflateSync(raw, { level: 9 })),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}

function buildIco(entries) {
  const header = Buffer.alloc(6);
  header.writeUInt16LE(0, 0); // reserved
  header.writeUInt16LE(1, 2); // icon type
  header.writeUInt16LE(entries.length, 4);

  const dir = Buffer.alloc(16 * entries.length);
  let offset = 6 + dir.length;
  const payloads = [];
  entries.forEach(({ size, data }, idx) => {
    const base = idx * 16;
    dir[base] = size >= 256 ? 0 : size;
    dir[base + 1] = size >= 256 ? 0 : size;
    dir[base + 2] = 0;
    dir[base + 3] = 0;
    dir.writeUInt16LE(1, base + 4); // planes
    dir.writeUInt16LE(32, base + 6); // bpp
    dir.writeUInt32LE(data.length, base + 8);
    dir.writeUInt32LE(offset, base + 12);
    payloads.push(data);
    offset += data.length;
  });
  return Buffer.concat([header, dir, ...payloads]);
}

function buildIcns(pngBySize) {
  const blocks = [];
  let total = 8;
  for (const [size, tag] of ICNS_TYPES) {
    const data = pngBySize.get(size);
    if (!data) continue;
    const hdr = Buffer.alloc(8);
    hdr.write(tag, 0, 4, "ascii");
    hdr.writeUInt32BE(data.length + 8, 4);
    blocks.push(hdr, data);
    total += data.length + 8;
  }
  const fileHdr = Buffer.alloc(8);
  fileHdr.write("icns", 0, 4, "ascii");
  fileHdr.writeUInt32BE(total, 4);
  return Buffer.concat([fileHdr, ...blocks]);
}

async function main() {
  await mkdir(iconsDir, { recursive: true });
  await mkdir(extIconsDir, { recursive: true });

  const useRsvg = hasCommand("rsvg-convert");
  const pngBySize = new Map();

  for (const size of ALL_SIZES) {
    const outPath = path.join(iconsDir, `icon-${size}.png`);
    if (useRsvg) {
      execFileSync("rsvg-convert", ["-w", String(size), "-h", String(size), "-o", outPath, masterSvg]);
      pngBySize.set(size, await readFile(outPath));
    } else {
      const buf = renderFallbackPng(size);
      await writeFile(outPath, buf);
      pngBySize.set(size, buf);
    }
  }

  // Extension icons + master SVG copy
  await copyFile(masterSvg, path.join(extIconsDir, "icon.svg"));
  for (const size of EXT_SIZES) {
    await writeFile(path.join(extIconsDir, `icon-${size}.png`), pngBySize.get(size));
  }

  // Windows .ico
  const icoEntries = ICO_SIZES.map((size) => ({ size, data: pngBySize.get(size) }));
  await writeFile(path.join(iconsDir, "nexusdm.ico"), buildIco(icoEntries));

  // macOS .icns
  await writeFile(path.join(iconsDir, "nexusdm.icns"), buildIcns(pngBySize));

  console.log(
    `Generated icons from assets/app-icon.svg (${useRsvg ? "rsvg-convert" : "pure-Node fallback"}): ` +
      `PNG [${ALL_SIZES.join(",")}], nexusdm.ico, nexusdm.icns, extension/icons.`,
  );
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});

import { deflateSync } from "node:zlib";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";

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

function renderIconPng(size) {
  const raw = Buffer.alloc((size * 4 + 1) * size);
  const bg = [0x1e, 0x1e, 0x1e, 0xff];
  const card = [0x2d, 0x2d, 0x2d, 0xff];
  const accent = [0x4a, 0x90, 0xe2, 0xff];

  const pad = size * 0.08;
  const border = Math.max(1, size * 0.05);
  const radius = size * 0.18;

  function insideRoundedRect(x, y, x0, y0, x1, y1, r) {
    if (x < x0 || x > x1 || y < y0 || y > y1) return false;
    const cx = x < x0 + r ? x0 + r : x > x1 - r ? x1 - r : x;
    const cy = y < y0 + r ? y0 + r : y > y1 - r ? y1 - r : y;
    const dx = x - cx;
    const dy = y - cy;
    return dx * dx + dy * dy <= r * r;
  }

  function distToSegment(px, py, x1, y1, x2, y2) {
    const dx = x2 - x1;
    const dy = y2 - y1;
    const len2 = dx * dx + dy * dy;
    let t = len2 === 0 ? 0 : ((px - x1) * dx + (py - y1) * dy) / len2;
    t = Math.max(0, Math.min(1, t));
    return Math.hypot(px - (x1 + t * dx), py - (y1 + t * dy));
  }

  const stroke = Math.max(0.9, size * 0.055);
  const cx = size * 0.5;

  for (let y = 0; y < size; y++) {
    const rowStart = y * (size * 4 + 1);
    raw[rowStart] = 0;
    for (let x = 0; x < size; x++) {
      const px = x + 0.5;
      const py = y + 0.5;
      let color = [0, 0, 0, 0];

      if (insideRoundedRect(px, py, 0, 0, size, size, radius)) {
        color = bg;
        if (insideRoundedRect(px, py, pad, pad, size - pad, size - pad, radius * 0.72)) {
          color = insideRoundedRect(
            px,
            py,
            pad + border,
            pad + border,
            size - pad - border,
            size - pad - border,
            radius * 0.55,
          )
            ? card
            : accent;
        }
      }

      const dShaft = distToSegment(px, py, cx, size * 0.23, cx, size * 0.58);
      const dLeft = distToSegment(px, py, cx, size * 0.58, size * 0.34, size * 0.42);
      const dRight = distToSegment(px, py, cx, size * 0.58, size * 0.66, size * 0.42);
      const dTray = distToSegment(px, py, size * 0.27, size * 0.72, size * 0.73, size * 0.72);
      if (Math.min(dShaft, dLeft, dRight, dTray) <= stroke) {
        color = accent;
      }

      const offset = rowStart + 1 + x * 4;
      raw[offset] = color[0];
      raw[offset + 1] = color[1];
      raw[offset + 2] = color[2];
      raw[offset + 3] = color[3];
    }
  }

  const signature = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(size, 0);
  ihdr.writeUInt32BE(size, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  return Buffer.concat([
    signature,
    pngChunk("IHDR", ihdr),
    pngChunk("IDAT", deflateSync(raw, { level: 9 })),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}

export async function generateIcons(outDir) {
  await mkdir(outDir, { recursive: true });
  for (const size of [16, 32, 48, 128]) {
    await writeFile(path.join(outDir, `icon-${size}.png`), renderIconPng(size));
  }
}

if (import.meta.url === `file://${process.argv[1]}`) {
  await generateIcons(path.resolve("icons"));
}

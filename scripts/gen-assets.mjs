// Generates deterministic placeholder / app icons (PNG + ICO) without external deps.
// Usage: node scripts/gen-assets.mjs
import { deflateSync } from "node:zlib";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");

const crcTable = (() => {
  const t = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    t[n] = c >>> 0;
  }
  return t;
})();

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) c = crcTable[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function chunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const td = Buffer.concat([Buffer.from(type, "ascii"), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(td), 0);
  return Buffer.concat([len, td, crc]);
}

function encodePng(width, height, rgba) {
  const stride = width * 4;
  const raw = Buffer.alloc((stride + 1) * height);
  for (let y = 0; y < height; y++) {
    raw[y * (stride + 1)] = 0;
    rgba.copy(raw, y * (stride + 1) + 1, y * stride, (y + 1) * stride);
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8;
  ihdr[9] = 6;
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", ihdr),
    chunk("IDAT", deflateSync(raw, { level: 9 })),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

// --- tiny vector rasterizer (supersampled) ---
const clamp01 = (v) => Math.max(0, Math.min(1, v));
const mix = (a, b, t) => a + (b - a) * t;

function sdRoundedRect(px, py, cx, cy, hw, hh, r) {
  const dx = Math.abs(px - cx) - (hw - r);
  const dy = Math.abs(py - cy) - (hh - r);
  const ax = Math.max(dx, 0);
  const ay = Math.max(dy, 0);
  return Math.hypot(ax, ay) + Math.min(Math.max(dx, dy), 0) - r;
}

function makeCanvas(size) {
  const data = new Float32Array(size * size * 4); // straight RGBA 0..1
  return {
    size,
    data,
    blend(i, r, g, b, a) {
      if (a <= 0) return;
      const dr = data[i], dg = data[i + 1], db = data[i + 2], da = data[i + 3];
      const oa = a + da * (1 - a);
      if (oa <= 0) return;
      data[i] = (r * a + dr * da * (1 - a)) / oa;
      data[i + 1] = (g * a + dg * da * (1 - a)) / oa;
      data[i + 2] = (b * a + db * da * (1 - a)) / oa;
      data[i + 3] = oa;
    },
    toPng() {
      const out = Buffer.alloc(size * size * 4);
      for (let i = 0; i < size * size; i++) {
        out[i * 4] = Math.round(clamp01(data[i * 4]) * 255);
        out[i * 4 + 1] = Math.round(clamp01(data[i * 4 + 1]) * 255);
        out[i * 4 + 2] = Math.round(clamp01(data[i * 4 + 2]) * 255);
        out[i * 4 + 3] = Math.round(clamp01(data[i * 4 + 3]) * 255);
      }
      return encodePng(size, size, out);
    },
  };
}

// draw(fn): fn(x, y) -> [r,g,b,a] in 0..1 unit coordinates (0..1)
function renderIcon(size, draw) {
  const canvas = makeCanvas(size);
  const S = 4;
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      let r = 0, g = 0, b = 0, hits = 0;
      for (let sy = 0; sy < S; sy++) {
        for (let sx = 0; sx < S; sx++) {
          const px = (x + (sx + 0.5) / S) / size;
          const py = (y + (sy + 0.5) / S) / size;
          const c = draw(px, py);
          if (!c) continue;
          r += c[0] * (c[3] ?? 1);
          g += c[1] * (c[3] ?? 1);
          b += c[2] * (c[3] ?? 1);
          hits++;
        }
      }
      if (hits === 0) continue;
      const i = (y * size + x) * 4;
      canvas.data[i] = r / hits;
      canvas.data[i + 1] = g / hits;
      canvas.data[i + 2] = b / hits;
      canvas.data[i + 3] = hits / (S * S);
    }
  }
  return canvas.toPng();
}

const rounded = (px, py, cx, cy, hw, hh, r) =>
  sdRoundedRect(px, py, cx, cy, hw, hh, r) <= 0;

function appIcon(px, py) {
  // EasyFolder: blue rounded square + white folder silhouette + four dots
  if (!rounded(px, py, 0.5, 0.5, 0.46, 0.46, 0.12)) return null;
  const t = py;
  const bg = [mix(0.16, 0.05, t), mix(0.62, 0.42, t), mix(0.98, 0.92, t)];
  // folder body
  if (rounded(px, py, 0.5, 0.56, 0.26, 0.18, 0.045)) {
    // 2x2 white dots inside
    const dx = Math.abs(px - 0.5), dy = Math.abs(py - 0.56);
    if ((dx > 0.035 && dx < 0.125) && (dy > 0.025 && dy < 0.105)) {
      if (!((dx > 0.06 && dx < 0.10) && (dy > 0.05 && dy < 0.08))) {
        return [0.82, 0.92, 1.0, 1];
      }
    }
    return [1, 1, 1, 1];
  }
  // folder tab
  if (rounded(px, py, 0.38, 0.36, 0.13, 0.055, 0.03)) return [0.93, 0.97, 1.0, 1];
  return bg;
}

function fileIcon(px, py) {
  // white page with folded corner + blue lines
  const inside = rounded(px, py, 0.5, 0.5, 0.3, 0.38, 0.05);
  if (!inside) return null;
  // folded corner (top-right)
  if (px > 0.62 && py < 0.38 && px - 0.62 > py - 0.12) {
    return [0.82, 0.86, 0.92, 1];
  }
  if (py > 0.48 && py < 0.78 && Math.abs(px - 0.5) < 0.2 && ((py * 22) % 1 < 0.28)) {
    return [0.24, 0.52, 0.95, 1];
  }
  return [0.97, 0.98, 1.0, 1];
}

function folderIcon(px, py) {
  // yellow folder
  if (rounded(px, py, 0.4, 0.34, 0.18, 0.06, 0.03)) return [0.98, 0.78, 0.25, 1];
  if (rounded(px, py, 0.5, 0.56, 0.38, 0.24, 0.06)) return [1.0, 0.84, 0.32, 1];
  if (rounded(px, py, 0.5, 0.52, 0.34, 0.03, 0.01)) return [1.0, 0.93, 0.62, 1];
  return null;
}

function missingIcon(px, py) {
  if (!rounded(px, py, 0.5, 0.5, 0.44, 0.44, 0.1)) return null;
  const d = Math.hypot(px - 0.5, py - 0.5);
  if (d < 0.2) return [0.72, 0.74, 0.78, 1];
  if (d < 0.13) return [0.36, 0.38, 0.42, 1];
  return [0.55, 0.57, 0.62, 1];
}

function buildIco(entries) {
  // entries: [{size, png}]
  const header = Buffer.alloc(6);
  header.writeUInt16LE(0, 0);
  header.writeUInt16LE(1, 2);
  header.writeUInt16LE(entries.length, 4);
  const dirs = [];
  let offset = 6 + entries.length * 16;
  for (const e of entries) {
    const d = Buffer.alloc(16);
    d[0] = e.size >= 256 ? 0 : e.size;
    d[1] = e.size >= 256 ? 0 : e.size;
    d[2] = 0;
    d[3] = 0;
    d.writeUInt16LE(1, 4);
    d.writeUInt16LE(32, 6);
    d.writeUInt32LE(e.png.length, 8);
    d.writeUInt32LE(offset, 12);
    dirs.push(d);
    offset += e.png.length;
  }
  return Buffer.concat([header, ...dirs, ...entries.map((e) => e.png)]);
}

function writeOut(rel, buf) {
  const p = join(root, rel);
  mkdirSync(dirname(p), { recursive: true });
  writeFileSync(p, buf);
  console.log("wrote", rel, buf.length);
}

// App icons (32 / 128 / 256 / 512) + ICO
const png32 = renderIcon(32, appIcon);
const png128 = renderIcon(128, appIcon);
const png256 = renderIcon(256, appIcon);
const png512 = renderIcon(512, appIcon);
writeOut("src-tauri/icons/32x32.png", png32);
writeOut("src-tauri/icons/128x128.png", png128);
writeOut("src-tauri/icons/128x128@2x.png", png256);
writeOut("src-tauri/icons/icon.png", png512);
writeOut(
  "src-tauri/icons/icon.ico",
  buildIco([
    { size: 32, png: png32 },
    { size: 128, png: png128 },
    { size: 256, png: png256 },
  ]),
);

// Fixture placeholder icons
writeOut("tests/fixtures/icons/app.png", renderIcon(128, appIcon));
writeOut("tests/fixtures/icons/file.png", renderIcon(128, fileIcon));
writeOut("tests/fixtures/icons/folder.png", renderIcon(128, folderIcon));
writeOut("tests/fixtures/icons/missing.png", renderIcon(128, missingIcon));

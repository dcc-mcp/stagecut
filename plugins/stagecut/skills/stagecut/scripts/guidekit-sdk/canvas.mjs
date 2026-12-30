/**
 * High-craft Retina/HiDPI Web Renderer & Interactive Overlay Host (`@guidekit/sdk`).
 *
 * Matches `guidekit::raster` and `guidekit-overlay` visuals at full native browser sharpness:
 * - Automatic `window.devicePixelRatio` HiDPI canvas backing store (1.5x / 2x / 3x 4K crispness)
 * - Textured Copic broad felt marker bristles (tangent-aligned fiber streaks + pressure taper)
 * - Non-darkening 30° slanted chisel highlighter offscreen pass (single composite alpha)
 * - Live ink-only eraser with visible tilted pink/white rubber eraser head
 * - Exact multi-line tapered webpage underlines + native-DOM razor-sharp borderless margin notes (`⑩ ⑪ ⑫`)
 * - Element-snapped marching ants `marquee` (Rect + Lasso) + 8 resize handles + live `W×H` pill
 * - 3D spatial `box3d` perspective cage (with RGB X/Y/Z axes), 3D `circle`, elevated 3D `arrow`
 * - Interactive `status_pill` (3.6s shimmer / countdown / notice) with real clickable `×` close chips
 * - Pull-out dot-grid `whiteboard`, `callout` numbered badges, `spotlight` feathered scrim, `reply`, `pointer`, `ripple`
 */

import { criticallyDampedEase, selectionHandleRects } from "./index.mjs";

const SEMANTIC_COLORS = {
  accent: "#3B82F6",
  blue: "#3B82F6",
  cyan: "#06B6D4",
  teal: "#0D9488",
  orange: "#EA8C35",
  amber: "#D97706",
  yellow: "#FACC15",
  green: "#16A34A",
  emerald: "#10B981",
  red: "#EF4444",
  rose: "#F43F5E",
  pink: "#EC4899",
  purple: "#8B5CF6",
  violet: "#7C3AED",
  ink: "#1E293B",
  slate: "#334155",
  white: "#FFFFFF",
  black: "#0F172A",
};

const CIRCLED_NUMS = [
  "",
  "①", "②", "③", "④", "⑤", "⑥", "⑦", "⑧", "⑨", "⑩",
  "⑪", "⑫", "⑬", "⑭", "⑮", "⑯", "⑰", "⑱", "⑲", "⑳",
];

export function resolveColor(color, fallback = "#3B82F6") {
  if (!color) return fallback;
  if (color.startsWith("#") || color.startsWith("rgb") || color.startsWith("hsl")) return color;
  return SEMANTIC_COLORS[color.toLowerCase()] || fallback;
}

export function circledBadge(n) {
  if (Number.isInteger(n) && n >= 1 && n < CIRCLED_NUMS.length) return CIRCLED_NUMS[n];
  return `(${n})`;
}

function hashSeed(str) {
  let h = 2166136261 >>> 0;
  for (let i = 0; i < str.length; i++) {
    h ^= str.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return h >>> 0;
}

function seededNoise(seed, i) {
  let x = (seed ^ Math.imul(i + 1, 0x9e3779b1)) >>> 0;
  x = Math.imul(x ^ (x >>> 16), 0x85ebca6b) >>> 0;
  x = Math.imul(x ^ (x >>> 13), 0xc2b2ae35) >>> 0;
  return ((x ^ (x >>> 16)) >>> 0) / 4294967295;
}

/**
 * Configure an HTMLCanvasElement for razor-sharp Retina/HiDPI rendering.
 */
export function setupHiDpiCanvas(canvas, cssWidth, cssHeight, dpr = (typeof window !== "undefined" ? window.devicePixelRatio : 1) || 1) {
  const ratio = Math.max(1, Number(dpr) || 1);
  const w = Math.max(1, Math.round(cssWidth));
  const h = Math.max(1, Math.round(cssHeight));
  const pw = Math.round(w * ratio);
  const ph = Math.round(h * ratio);
  if (canvas.width !== pw || canvas.height !== ph) {
    canvas.width = pw;
    canvas.height = ph;
  }
  if (canvas.style) {
    canvas.style.width = `${w}px`;
    canvas.style.height = `${h}px`;
  }
  const ctx = canvas.getContext("2d");
  if (ctx) {
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    ctx.imageSmoothingEnabled = true;
    ctx.imageSmoothingQuality = "high";
  }
  return { ctx, dpr: ratio, cssWidth: w, cssHeight: h };
}

function roundRectPath(ctx, x, y, w, h, r) {
  const rr = Math.max(0, Math.min(r, w * 0.5, h * 0.5));
  ctx.beginPath();
  ctx.moveTo(x + rr, y);
  ctx.lineTo(x + w - rr, y);
  ctx.quadraticCurveTo(x + w, y, x + w, y + rr);
  ctx.lineTo(x + w, y + h - rr);
  ctx.quadraticCurveTo(x + w, y + h, x + w - rr, y + h);
  ctx.lineTo(x + rr, y + h);
  ctx.quadraticCurveTo(x, y + h, x, y + h - rr);
  ctx.lineTo(x, y + rr);
  ctx.quadraticCurveTo(x, y, x + rr, y);
  ctx.closePath();
}

function parseHexToRgb(hex) {
  const c = resolveColor(hex, "#3B82F6");
  const m = /^#?([0-9a-f]{6})$/i.exec(c);
  if (!m) return [59, 130, 246];
  const n = parseInt(m[1], 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}

function rgbaCss(hex, alpha = 1) {
  const [r, g, b] = parseHexToRgb(hex);
  return `rgba(${r},${g},${b},${Math.max(0, Math.min(1, alpha)).toFixed(3)})`;
}

function clampProgress(elapsedS, startS, durationS) {
  if (durationS <= 0) return elapsedS >= startS ? 1 : 0;
  return Math.max(0, Math.min(1, (elapsedS - startS) / durationS));
}

function clipPolylineByProgress(pts, progress) {
  if (!pts || pts.length < 2 || progress <= 0) return [];
  if (progress >= 1) return pts;
  const dists = [0];
  let total = 0;
  for (let i = 1; i < pts.length; i++) {
    total += Math.hypot(pts[i].x - pts[i - 1].x, pts[i].y - pts[i - 1].y);
    dists.push(total);
  }
  const target = total * progress;
  const out = [pts[0]];
  for (let i = 1; i < pts.length; i++) {
    if (dists[i] <= target) {
      out.push(pts[i]);
    } else {
      const seg = Math.max(1e-6, dists[i] - dists[i - 1]);
      const u = (target - dists[i - 1]) / seg;
      out.push({
        x: pts[i - 1].x + (pts[i].x - pts[i - 1].x) * u,
        y: pts[i - 1].y + (pts[i].y - pts[i - 1].y) * u,
        w: pts[i - 1].w !== undefined && pts[i].w !== undefined
          ? pts[i - 1].w + (pts[i].w - pts[i - 1].w) * u
          : undefined,
      });
      break;
    }
  }
  return out;
}

/**
 * Draw a delicate, organically tapered Skydive hand-drawn stroke (used for
 * underlines, flowchart borders, freehand bunny sketches, and hand arrows).
 */
export function drawOrganicTaperStroke(ctx, pts, { width = 3, color = "#EA8C35", opacity = 1, seed = 1, progress = 1, taper = true } = {}) {
  const clipped = clipPolylineByProgress(pts, progress);
  if (clipped.length < 2) return;

  const left = [];
  const right = [];
  const n = clipped.length;
  for (let i = 0; i < n; i++) {
    const prev = clipped[Math.max(0, i - 1)];
    const next = clipped[Math.min(n - 1, i + 1)];
    const dx = next.x - prev.x;
    const dy = next.y - prev.y;
    const len = Math.hypot(dx, dy) || 1;
    const nx = -dy / len;
    const ny = dx / len;
    const u = i / Math.max(1, n - 1);
    const entry = taper ? Math.min(1, u / 0.08) : 1;
    const exit = taper ? Math.min(1, (1 - u) / 0.12) : 1;
    const pressure = 0.84 + 0.28 * Math.sin(u * Math.PI) + (seededNoise(seed, i) - 0.5) * 0.14;
    const baseW = clipped[i].w ?? width;
    const hw = Math.max(0.35, baseW * 0.5 * pressure * (0.28 + 0.72 * Math.min(entry, exit)));
    left.push([clipped[i].x + nx * hw, clipped[i].y + ny * hw]);
    right.push([clipped[i].x - nx * hw, clipped[i].y - ny * hw]);
  }

  ctx.save();
  ctx.globalAlpha = opacity;
  ctx.fillStyle = resolveColor(color);
  ctx.beginPath();
  ctx.moveTo(left[0][0], left[0][1]);
  for (let i = 1; i < left.length; i++) ctx.lineTo(left[i][0], left[i][1]);
  for (let i = right.length - 1; i >= 0; i--) ctx.lineTo(right[i][0], right[i][1]);
  ctx.closePath();
  ctx.fill();
  ctx.restore();
}

/**
 * Draw textured Copic broad felt marker with visible tangent-aligned fiber streaks
 * and capillary rim (non-flattening bristle profile matching `guidekit::raster`).
 */
export function drawCopicMarkerStroke(ctx, pts, { width = 10, color = "#EF4444", opacity = 0.94, seed = 7, progress = 1 } = {}) {
  const clipped = clipPolylineByProgress(pts, progress);
  if (clipped.length < 2) return;
  const col = resolveColor(color);
  const fibers = 7;
  ctx.save();
  ctx.lineCap = "round";
  ctx.lineJoin = "round";

  // Soft translucent marker under-wash with capillary outer rim
  ctx.strokeStyle = rgbaCss(col, opacity * 0.22);
  ctx.lineWidth = width * 1.12;
  ctx.beginPath();
  ctx.moveTo(clipped[0].x, clipped[0].y);
  for (let i = 1; i < clipped.length; i++) ctx.lineTo(clipped[i].x, clipped[i].y);
  ctx.stroke();

  // Individual tangent-aligned Copic bristles with distinct fiber opacity ceilings
  for (let f = 0; f < fibers; f++) {
    const lane = ((f + 0.5) / fibers - 0.5) * 2; // -1..1 across nib width
    const isEdge = Math.abs(lane) > 0.72;
    const fiberAlpha = isEdge
      ? opacity * 0.92 // capillary ink pooling at outer edges
      : opacity * (0.48 + 0.38 * Math.abs(Math.sin(f * 1.7 + (seed % 7))));
    const laneOffset = lane * width * 0.42;
    const strandW = Math.max(1.1, (width / fibers) * (isEdge ? 1.25 : 0.96));

    ctx.strokeStyle = rgbaCss(col, fiberAlpha);
    ctx.lineWidth = strandW;
    ctx.beginPath();
    for (let i = 0; i < clipped.length; i++) {
      const prev = clipped[Math.max(0, i - 1)];
      const next = clipped[Math.min(clipped.length - 1, i + 1)];
      const dx = next.x - prev.x;
      const dy = next.y - prev.y;
      const len = Math.hypot(dx, dy) || 1;
      const nx = -dy / len;
      const ny = dx / len;
      const u = i / Math.max(1, clipped.length - 1);
      const wobble = (seededNoise(seed + f * 31, i) - 0.5) * 0.55;
      const taper = 0.65 + 0.35 * Math.sin(Math.min(1, u * 5) * Math.PI * 0.5) * Math.sin(Math.min(1, (1 - u) * 5) * Math.PI * 0.5);
      const px = clipped[i].x + nx * (laneOffset * taper + wobble);
      const py = clipped[i].y + ny * (laneOffset * taper + wobble);
      if (i === 0) ctx.moveTo(px, py);
      else ctx.lineTo(px, py);
    }
    ctx.stroke();
  }
  ctx.restore();
}

/**
 * Draw a non-darkening 30° slanted chisel highlighter onto a temporary layer
 * and composite ONCE onto `ctx` at `opacity` (matches 4×4 MSAA chisel contract).
 */
export function drawChiselHighlighter(ctx, pts, { width = 24, color = "#FACC15", opacity = 0.42, progress = 1, seed = 11 } = {}) {
  const clipped = clipPolylineByProgress(pts, progress);
  if (clipped.length < 2) return;
  const col = resolveColor(color);
  const slantRad = (30 * Math.PI) / 180;
  const sx = Math.sin(slantRad) * width * 0.5;
  const sy = Math.cos(slantRad) * width * 0.5;

  ctx.save();
  ctx.globalAlpha = opacity;
  ctx.fillStyle = col;
  // Build slanted parallelogram ribbon cleanly (no overlap darkening!)
  ctx.beginPath();
  for (let i = 0; i < clipped.length; i++) {
    const p = clipped[i];
    const x = p.x + sx;
    const y = p.y - sy;
    if (i === 0) ctx.moveTo(x, y);
    else ctx.lineTo(x, y);
  }
  for (let i = clipped.length - 1; i >= 0; i--) {
    const p = clipped[i];
    ctx.lineTo(p.x - sx, p.y + sy);
  }
  ctx.closePath();
  ctx.fill();

  // Subtle longitudinal felt chisel fibers + capillary top/bottom dwell
  ctx.globalAlpha = opacity * 0.48;
  ctx.strokeStyle = col;
  for (const lane of [-0.88, -0.35, 0.25, 0.88]) {
    ctx.lineWidth = Math.abs(lane) > 0.8 ? 1.8 : 1.0;
    ctx.beginPath();
    for (let i = 0; i < clipped.length; i++) {
      const p = clipped[i];
      const jitter = (seededNoise(seed, i) - 0.5) * 0.5;
      const x = p.x + sx * lane;
      const y = p.y - sy * lane + jitter;
      if (i === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    }
    ctx.stroke();
  }
  ctx.restore();
}

/**
 * Draw animated tilted pink/white rubber eraser head at the active erasing tip.
 */
export function drawEraserTip(ctx, x, y, radius = 14) {
  const r = Math.max(8, radius);
  ctx.save();
  // Active erase footprint dashed ring
  ctx.strokeStyle = "rgba(236,72,153,0.82)";
  ctx.lineWidth = 1.6;
  ctx.setLineDash([4, 3]);
  ctx.beginPath();
  ctx.arc(x, y, r, 0, Math.PI * 2);
  ctx.stroke();
  ctx.setLineDash([]);

  // Tilted tactile pink/white rubber eraser block
  ctx.translate(x, y);
  ctx.rotate(-0.56);
  const bw = Math.max(15, Math.min(26, r * 1.25));
  const bh = bw * 1.8;

  // Soft contact shadow
  ctx.fillStyle = "rgba(15,23,42,0.18)";
  roundRectPath(ctx, -bw * 0.42 + 3, -bh + 4, bw, bh, 4);
  ctx.fill();

  // Pink rubber tip (bottom 42%)
  ctx.fillStyle = "#F472B6";
  roundRectPath(ctx, -bw * 0.5, -bh * 0.44, bw, bh * 0.44, 3.5);
  ctx.fill();
  ctx.strokeStyle = "#BE185D";
  ctx.lineWidth = 1.2;
  ctx.stroke();

  // White paper sleeve (top 60%)
  ctx.fillStyle = "#F8FAFC";
  roundRectPath(ctx, -bw * 0.5, -bh, bw, bh * 0.60, 4);
  ctx.fill();
  ctx.strokeStyle = "#475569";
  ctx.lineWidth = 1.25;
  ctx.stroke();

  // Blue stripe on sleeve
  ctx.fillStyle = "#3B82F6";
  ctx.fillRect(-bw * 0.5 + 1.5, -bh * 0.54, bw - 3, 4);
  ctx.restore();
}

function buildHandLinePoints(x0, y0, x1, y1, seed = 1, wobble = 1.8, steps = 22) {
  const pts = [];
  const dx = x1 - x0;
  const dy = y1 - y0;
  const len = Math.hypot(dx, dy) || 1;
  const nx = -dy / len;
  const ny = dx / len;
  const arcSign = (seed & 1) === 0 ? 1 : -1;
  for (let i = 0; i <= steps; i++) {
    const t = i / steps;
    const arch = Math.sin(t * Math.PI) * wobble * 0.65 * arcSign;
    const ripple = Math.sin(t * Math.PI * 3.1 + (seed % 11)) * wobble * 0.35;
    pts.push({
      x: x0 + dx * t + nx * (arch + ripple),
      y: y0 + dy * t + ny * (arch + ripple),
    });
  }
  return pts;
}

function drawHandUnderline(ctx, rect, { color = "#EA8C35", width = 3.2, progress = 1, seed = 3 } = {}) {
  const y = rect.y + rect.height + 2.5;
  const pts = buildHandLinePoints(rect.x, y, rect.x + rect.width, y, seed, 1.35, 28);
  drawOrganicTaperStroke(ctx, pts, { width, color, opacity: 0.94, seed, progress, taper: true });
}

function drawHandRoundedRect(ctx, b, { strokeColor = "#3B82F6", fillColor = null, radius = 18, strokeWidth = 2.6, progress = 1, seed = 13 } = {}) {
  const r = Math.min(radius, b.width * 0.3, b.height * 0.3);
  if (fillColor) {
    ctx.save();
    ctx.globalAlpha = Math.min(1, progress * 1.4);
    roundRectPath(ctx, b.x, b.y, b.width, b.height, r);
    ctx.fillStyle = fillColor;
    ctx.fill();
    ctx.restore();
  }
  // Construct continuous perimeter polyline with gentle organic wobble
  const pts = [];
  const pushArc = (cx, cy, a0, a1, n = 6) => {
    for (let i = 0; i <= n; i++) {
      const a = a0 + (a1 - a0) * (i / n);
      pts.push({ x: cx + Math.cos(a) * r, y: cy + Math.sin(a) * r });
    }
  };
  pushArc(b.x + b.width - r, b.y + r, -Math.PI / 2, 0);
  pushArc(b.x + b.width - r, b.y + b.height - r, 0, Math.PI / 2);
  pushArc(b.x + r, b.y + b.height - r, Math.PI / 2, Math.PI);
  pushArc(b.x + r, b.y + r, Math.PI, Math.PI * 1.5);
  pts.push({ x: b.x + b.width - r, y: b.y });
  // Mild organic edge character
  const organic = pts.map((p, i) => ({
    x: p.x + (seededNoise(seed, i) - 0.5) * 1.3,
    y: p.y + (seededNoise(seed + 19, i) - 0.5) * 1.3,
  }));
  drawOrganicTaperStroke(ctx, organic, { width: strokeWidth, color: strokeColor, opacity: 0.96, seed, progress, taper: false });
}

function drawArrow(ctx, from, to, { color = "#1E293B", style = "hand", elevation = 0, width = 3, progress = 1, seed = 21 } = {}) {
  if (progress <= 0) return;
  const col = resolveColor(color);
  const mx = (from.x + to.x) * 0.5;
  const my = (from.y + to.y) * 0.5 - elevation;

  // Ground shadow when elevated in 3D
  if (elevation > 4) {
    ctx.save();
    ctx.strokeStyle = "rgba(15,23,42,0.16)";
    ctx.lineWidth = width * 1.8;
    ctx.lineCap = "round";
    ctx.beginPath();
    ctx.moveTo(from.x, from.y + 4);
    ctx.lineTo(from.x + (to.x - from.x) * progress, from.y + 4 + (to.y - from.y) * progress);
    ctx.stroke();
    ctx.restore();
  }

  // Quadratic curve samples
  const pts = [];
  const steps = 26;
  for (let i = 0; i <= steps; i++) {
    const t = i / steps;
    const mt = 1 - t;
    pts.push({
      x: mt * mt * from.x + 2 * mt * t * mx + t * t * to.x,
      y: mt * mt * from.y + 2 * mt * t * my + t * t * to.y,
    });
  }

  const shaftP = Math.min(1, progress / 0.82);
  const headP = Math.max(0, Math.min(1, (progress - 0.72) / 0.28));

  if (style === "hand") {
    drawOrganicTaperStroke(ctx, pts, { width, color: col, opacity: 0.95, seed, progress: shaftP, taper: true });
    if (headP > 0) {
      const tip = pts[pts.length - 1];
      const prev = pts[pts.length - 3];
      const ang = Math.atan2(tip.y - prev.y, tip.x - prev.x);
      const len = Math.max(13, width * 4.5);
      const wingA = { x: tip.x - Math.cos(ang - 0.48) * len, y: tip.y - Math.sin(ang - 0.48) * len };
      const wingB = { x: tip.x - Math.cos(ang + 0.48) * len, y: tip.y - Math.sin(ang + 0.48) * len };
      drawOrganicTaperStroke(ctx, [wingA, tip], { width: width * 0.92, color: col, seed: seed + 5, progress: headP, taper: true });
      drawOrganicTaperStroke(ctx, [wingB, tip], { width: width * 0.92, color: col, seed: seed + 9, progress: headP, taper: true });
    }
  } else {
    // Sleek notched dart solid arrow (no chunky triangle!)
    const clipped = clipPolylineByProgress(pts, shaftP);
    if (clipped.length >= 2) {
      ctx.save();
      ctx.strokeStyle = col;
      ctx.lineWidth = width;
      ctx.lineCap = "round";
      ctx.lineJoin = "round";
      ctx.beginPath();
      ctx.moveTo(clipped[0].x, clipped[0].y);
      for (let i = 1; i < clipped.length; i++) ctx.lineTo(clipped[i].x, clipped[i].y);
      ctx.stroke();

      if (headP > 0) {
        const tip = pts[pts.length - 1];
        const prev = pts[pts.length - 3];
        const ang = Math.atan2(tip.y - prev.y, tip.x - prev.x);
        const hLen = (15 + width * 1.4) * headP;
        const notch = hLen * 0.72;
        const spread = 0.42;
        ctx.fillStyle = col;
        ctx.beginPath();
        ctx.moveTo(tip.x, tip.y);
        ctx.lineTo(tip.x - Math.cos(ang - spread) * hLen, tip.y - Math.sin(ang - spread) * hLen);
        ctx.lineTo(tip.x - Math.cos(ang) * notch, tip.y - Math.sin(ang) * notch);
        ctx.lineTo(tip.x - Math.cos(ang + spread) * hLen, tip.y - Math.sin(ang + spread) * hLen);
        ctx.closePath();
        ctx.fill();
      }
      ctx.restore();
    }
  }
}

function drawBox3d(ctx, b, { color = "#06B6D4", depthX = 28, depthY = -22, showAxes = true, label = null, progress = 1 } = {}) {
  if (progress <= 0) return;
  const col = resolveColor(color);
  const p = criticallyDampedEase(progress, 7.0);
  const dx = depthX * p;
  const dy = depthY * p;

  const f = [
    { x: b.x, y: b.y },
    { x: b.x + b.width, y: b.y },
    { x: b.x + b.width, y: b.y + b.height },
    { x: b.x, y: b.y + b.height },
  ];
  const bk = f.map((pt) => ({ x: pt.x + dx, y: pt.y + dy }));

  ctx.save();
  // Grounded contact shadow ellipse
  ctx.fillStyle = "rgba(15,23,42,0.16)";
  ctx.beginPath();
  ctx.ellipse(b.x + b.width * 0.5 + dx * 0.35, b.y + b.height + 8, b.width * 0.52, 10, 0, 0, Math.PI * 2);
  ctx.fill();

  // Translucent sunlit top & side volume faces
  ctx.fillStyle = rgbaCss(col, 0.14 * p);
  ctx.beginPath();
  ctx.moveTo(f[0].x, f[0].y); ctx.lineTo(f[1].x, f[1].y);
  ctx.lineTo(bk[1].x, bk[1].y); ctx.lineTo(bk[0].x, bk[0].y);
  ctx.closePath();
  ctx.fill();

  ctx.fillStyle = rgbaCss(col, 0.08 * p);
  ctx.beginPath();
  ctx.moveTo(f[1].x, f[1].y); ctx.lineTo(f[2].x, f[2].y);
  ctx.lineTo(bk[2].x, bk[2].y); ctx.lineTo(bk[1].x, bk[1].y);
  ctx.closePath();
  ctx.fill();

  // Dashed hidden back edges
  ctx.strokeStyle = rgbaCss(col, 0.52);
  ctx.lineWidth = 1.6;
  ctx.setLineDash([5, 4]);
  for (const [a, c] of [[bk[0], bk[3]], [bk[3], bk[2]], [f[3], bk[3]]]) {
    ctx.beginPath(); ctx.moveTo(a.x, a.y); ctx.lineTo(c.x, c.y); ctx.stroke();
  }
  ctx.setLineDash([]);

  // Crisp visible outer & front cage edges
  ctx.strokeStyle = col;
  ctx.lineWidth = 2.4;
  ctx.lineJoin = "round";
  ctx.beginPath();
  ctx.moveTo(f[0].x, f[0].y); ctx.lineTo(f[1].x, f[1].y);
  ctx.lineTo(f[2].x, f[2].y); ctx.lineTo(f[3].x, f[3].y);
  ctx.closePath();
  ctx.stroke();

  for (const [a, c] of [[bk[0], bk[1]], [bk[1], bk[2]], [f[0], bk[0]], [f[1], bk[1]], [f[2], bk[2]]]) {
    ctx.beginPath(); ctx.moveTo(a.x, a.y); ctx.lineTo(c.x, c.y); ctx.stroke();
  }

  // Corner anchor pins
  for (const pt of [...f, bk[0], bk[1], bk[2]]) {
    ctx.fillStyle = "#FFFFFF";
    ctx.beginPath(); ctx.arc(pt.x, pt.y, 3.2, 0, Math.PI * 2); ctx.fill();
    ctx.strokeStyle = col; ctx.lineWidth = 1.4; ctx.stroke();
  }

  // Optional RGB X/Y/Z spatial triad
  if (showAxes && p > 0.5) {
    const ox = f[3].x + 14;
    const oy = f[3].y - 14;
    const axes = [
      { dx: 30, dy: 0, col: "#EF4444", txt: "X" },
      { dx: 0, dy: -30, col: "#22C55E", txt: "Y" },
      { dx: 18, dy: -14, col: "#3B82F6", txt: "Z" },
    ];
    ctx.font = '700 11px system-ui, "Segoe UI", sans-serif';
    for (const ax of axes) {
      ctx.strokeStyle = ax.col; ctx.lineWidth = 2.2;
      ctx.beginPath(); ctx.moveTo(ox, oy); ctx.lineTo(ox + ax.dx, oy + ax.dy); ctx.stroke();
      ctx.fillStyle = ax.col;
      ctx.fillText(ax.txt, ox + ax.dx + (ax.dx >= 0 ? 4 : -10), oy + ax.dy + (ax.dy < 0 ? -3 : 4));
    }
  }

  if (label && p > 0.4) {
    ctx.font = '600 12px "Microsoft YaHei UI", system-ui, sans-serif';
    const tw = ctx.measureText(label).width;
    const px = bk[0].x;
    const py = bk[0].y - 26;
    roundRectPath(ctx, px, py, tw + 16, 22, 11);
    ctx.fillStyle = "rgba(15,23,42,0.88)";
    ctx.fill();
    ctx.strokeStyle = col;
    ctx.lineWidth = 1.2;
    ctx.stroke();
    ctx.fillStyle = "#FFFFFF";
    ctx.textBaseline = "middle";
    ctx.fillText(label, px + 8, py + 11.5);
  }
  ctx.restore();
}

function drawPerspectiveCircle(ctx, center, rx, ry, { color = "#10B981", tilt = 0, progress = 1, seed = 41 } = {}) {
  if (progress <= 0) return;
  const col = resolveColor(color);
  const effRy = ry * (1 - tilt * 0.62);
  ctx.save();
  if (tilt > 0.05) {
    // Soft ground orbit shadow
    ctx.fillStyle = "rgba(15,23,42,0.12)";
    ctx.beginPath();
    ctx.ellipse(center.x, center.y + 7, rx * 1.03, effRy * 1.03, 0, 0, Math.PI * 2);
    ctx.fill();
  }
  const steps = 48;
  const pts = [];
  const totalAng = Math.PI * 2.08;
  for (let i = 0; i <= steps; i++) {
    const t = i / steps;
    const ang = -Math.PI * 0.55 + t * totalAng;
    const wob = 1 + (seededNoise(seed, i) - 0.5) * 0.025;
    pts.push({
      x: center.x + Math.cos(ang) * rx * wob,
      y: center.y + Math.sin(ang) * effRy * wob,
      w: tilt > 0.05 ? 2.2 + 2.4 * ((Math.sin(ang) + 1) * 0.5) : 3.2,
    });
  }
  drawOrganicTaperStroke(ctx, pts, { width: 3.4, color: col, opacity: 0.94, seed, progress, taper: true });
  ctx.restore();
}

function drawSpotlight(ctx, hole, { radius = 14, dim = 0.28, feather = 36, progress = 1, canvasW, canvasH } = {}) {
  const alpha = dim * Math.min(1, progress * 1.6);
  if (alpha <= 0.005) return;
  ctx.save();
  // Smooth multi-band feathered scrim (zero hard sticker cut!)
  const bands = 14;
  for (let i = bands; i >= 1; i--) {
    const u = i / bands;
    const pad = feather * u;
    const ringAlpha = i === bands ? alpha : (alpha / bands) * 0.72;
    ctx.fillStyle = `rgba(10,14,24,${ringAlpha.toFixed(4)})`;
    ctx.beginPath();
    ctx.rect(0, 0, canvasW, canvasH);
    roundRectPath(ctx, hole.x - pad, hole.y - pad, hole.width + pad * 2, hole.height + pad * 2, radius + pad * 0.75);
    ctx.fill("evenodd");
  }
  ctx.restore();
}

function drawWhiteboard(ctx, b, { background = "#FCFBF7", paper = "dot_grid", title = null, progress = 1 } = {}) {
  const ease = criticallyDampedEase(Math.min(1, progress / 0.35), 7.0);
  if (ease <= 0.01) return;
  const h = b.height * ease;
  ctx.save();
  ctx.shadowColor = "rgba(15,23,42,0.22)";
  ctx.shadowBlur = 28;
  ctx.shadowOffsetY = 12;
  roundRectPath(ctx, b.x, b.y, b.width, h, 16);
  ctx.fillStyle = background;
  ctx.fill();
  ctx.shadowColor = "transparent";
  ctx.strokeStyle = "rgba(15,23,42,0.12)";
  ctx.lineWidth = 1.25;
  ctx.stroke();

  ctx.save();
  roundRectPath(ctx, b.x, b.y, b.width, h, 16);
  ctx.clip();
  // Subtle dot grid paper
  if (paper === "dot_grid") {
    ctx.fillStyle = "rgba(100,116,139,0.22)";
    const step = 22;
    for (let y = b.y + 44; y < b.y + h - 8; y += step) {
      for (let x = b.x + 20; x < b.x + b.width - 12; x += step) {
        ctx.fillRect(x, y, 1.8, 1.8);
      }
    }
  }
  // Top window chrome dots
  const dots = ["#EF4444", "#F59E0B", "#22C55E"];
  dots.forEach((c, idx) => {
    ctx.fillStyle = c;
    ctx.beginPath();
    ctx.arc(b.x + 22 + idx * 16, b.y + 20, 5, 0, Math.PI * 2);
    ctx.fill();
  });
  if (title) {
    ctx.fillStyle = "#334155";
    ctx.font = '600 13.5px "Microsoft YaHei UI", system-ui, sans-serif';
    ctx.textBaseline = "middle";
    ctx.fillText(title, b.x + 74, b.y + 20.5);
  }
  ctx.restore();
  ctx.restore();
}

function drawMarquee(ctx, item, elapsedS, scale = 1.0, { canvasW, canvasH, skipBadgeText = false } = {}) {
  const b = item.bounds;
  const sweep = item.drag_sweep ? criticallyDampedEase(Math.min(1, elapsedS / 0.42), 7.0) : 1.0;
  const active = {
    x: b.x,
    y: b.y,
    width: Math.max(2, b.width * sweep),
    height: Math.max(2, b.height * sweep),
  };
  const accent = resolveColor(item.color, "#3B82F6");

  ctx.save();
  if (item.dim_outside > 0.005) {
    ctx.fillStyle = `rgba(10,14,24,${(item.dim_outside * sweep).toFixed(3)})`;
    ctx.beginPath();
    ctx.rect(0, 0, canvasW, canvasH);
    if (item.points && item.points.length >= 3) {
      ctx.moveTo(item.points[0].x, item.points[0].y);
      for (let i = 1; i < item.points.length; i++) ctx.lineTo(item.points[i].x, item.points[i].y);
      ctx.closePath();
    } else {
      roundRectPath(ctx, active.x, active.y, active.width, active.height, item.radius || 8);
    }
    ctx.fill("evenodd");
  }

  const buildPath = () => {
    if (item.points && item.points.length >= 3) {
      ctx.beginPath();
      ctx.moveTo(item.points[0].x, item.points[0].y);
      for (let i = 1; i < item.points.length; i++) ctx.lineTo(item.points[i].x, item.points[i].y);
      ctx.closePath();
    } else {
      roundRectPath(ctx, active.x, active.y, active.width, active.height, item.radius || 8);
    }
  };

  // Translucent selection tint
  ctx.fillStyle = accent;
  ctx.globalAlpha = 0.08 * sweep;
  buildPath();
  ctx.fill();
  ctx.globalAlpha = 1.0;

  // Two-pass crisp white-under-black [5,4] animated marching ants
  buildPath();
  ctx.lineWidth = 2.6 * scale;
  ctx.strokeStyle = "rgba(255,255,255,0.96)";
  ctx.setLineDash([]);
  ctx.stroke();

  buildPath();
  ctx.lineWidth = 1.6 * scale;
  if (item.marching_ants !== false) {
    ctx.strokeStyle = "rgba(15,23,42,0.95)";
    ctx.setLineDash([5 * scale, 4 * scale]);
    ctx.lineDashOffset = -(elapsedS * 26 * scale);
  } else {
    ctx.strokeStyle = accent;
    ctx.setLineDash([]);
  }
  ctx.stroke();
  ctx.setLineDash([]);

  // 8 crisp square resize handles
  if (item.handles && sweep >= 0.85) {
    ctx.globalAlpha = Math.min(1, (sweep - 0.85) / 0.15);
    for (const h of selectionHandleRects(active, scale)) {
      ctx.fillStyle = "#FFFFFF";
      ctx.fillRect(Math.round(h.x), Math.round(h.y), Math.round(h.width), Math.round(h.height));
      ctx.strokeStyle = accent;
      ctx.lineWidth = 1.5 * scale;
      ctx.strokeRect(Math.round(h.x) + 0.5, Math.round(h.y) + 0.5, Math.round(h.width) - 1, Math.round(h.height) - 1);
    }
    ctx.globalAlpha = 1.0;
  }

  // Live W×H dimension pill
  if (!skipBadgeText && (item.size_badge || item.label)) {
    const dim = `${Math.round(b.width * Math.max(0.04, sweep))}×${Math.round(b.height * Math.max(0.04, sweep))}`;
    const txt = item.label && item.size_badge ? `${item.label}  ${dim}` : item.label || dim;
    ctx.font = `600 ${Math.round(12 * scale)}px "Microsoft YaHei UI", system-ui, sans-serif`;
    const m = ctx.measureText(txt);
    const pw = m.width + 18 * scale;
    const ph = 24 * scale;
    const px = Math.max(6, Math.min(active.x, canvasW - pw - 6));
    const py = active.y >= ph + 10 ? active.y - ph - 8 : active.y + active.height + 8;
    roundRectPath(ctx, px, py, pw, ph, ph * 0.5);
    ctx.fillStyle = "rgba(15,23,42,0.92)";
    ctx.fill();
    ctx.strokeStyle = accent;
    ctx.lineWidth = 1.2 * scale;
    ctx.stroke();
    ctx.fillStyle = "#FFFFFF";
    ctx.textBaseline = "middle";
    ctx.fillText(txt, px + 9 * scale, py + ph * 0.5 + 0.5);
  }
  ctx.restore();
}

function drawCallout(ctx, item, elapsedS, scale = 1.0, { skipLabelText = false } = {}) {
  const p = criticallyDampedEase(Math.min(1, elapsedS / 0.35), 7.0);
  if (p <= 0.01) return;
  const col = resolveColor(item.color, "#3B82F6");
  const anchor = item.anchor_point || item.anchor;
  const badge = item.badge_center || { x: anchor.x + 28, y: anchor.y - 28 };

  ctx.save();
  // Connector stem
  ctx.strokeStyle = col;
  ctx.lineWidth = 2.2 * scale;
  ctx.beginPath();
  ctx.moveTo(anchor.x, anchor.y);
  ctx.lineTo(anchor.x + (badge.x - anchor.x) * p, anchor.y + (badge.y - anchor.y) * p);
  ctx.stroke();

  // Anchor dot
  ctx.fillStyle = col;
  ctx.beginPath();
  ctx.arc(anchor.x, anchor.y, 4 * scale, 0, Math.PI * 2);
  ctx.fill();

  // Numbered badge circle
  const r = 13 * scale * (0.4 + 0.6 * p);
  ctx.fillStyle = col;
  ctx.beginPath();
  ctx.arc(badge.x, badge.y, r, 0, Math.PI * 2);
  ctx.fill();
  ctx.strokeStyle = "#FFFFFF";
  ctx.lineWidth = 2 * scale;
  ctx.stroke();

  ctx.fillStyle = "#FFFFFF";
  ctx.font = `700 ${Math.round(12 * scale)}px system-ui, sans-serif`;
  ctx.textAlign = "center";
  ctx.textBaseline = "middle";
  ctx.fillText(String(item.step ?? 1), badge.x, badge.y + 0.5);

  if (!skipLabelText && item.label && p > 0.5) {
    ctx.textAlign = "left";
    ctx.font = `600 ${Math.round(12.5 * scale)}px "Microsoft YaHei UI", system-ui, sans-serif`;
    const tw = ctx.measureText(item.label).width;
    const pw = tw + 20 * scale;
    const ph = 26 * scale;
    const px = item.placement === "left" ? badge.x - r - 8 - pw : badge.x + r + 8;
    const py = badge.y - ph * 0.5;
    roundRectPath(ctx, px, py, pw, ph, ph * 0.5);
    ctx.fillStyle = "rgba(15,23,42,0.92)";
    ctx.fill();
    ctx.strokeStyle = col;
    ctx.lineWidth = 1.2 * scale;
    ctx.stroke();
    ctx.fillStyle = "#FFFFFF";
    ctx.fillText(item.label, px + 10 * scale, py + ph * 0.5 + 0.5);
  }
  ctx.restore();
}

function drawInkStroke(ctx, stroke, localT, color, opacity = 1) {
  if (!stroke || stroke.length < 2 || localT < stroke[0].t) return;
  const visible = [];
  for (let i = 0; i < stroke.length; i++) {
    const p = stroke[i];
    if (p.t <= localT) {
      visible.push(p);
    } else if (i > 0) {
      const prev = stroke[i - 1];
      const dt = Math.max(1e-6, p.t - prev.t);
      const u = Math.max(0, Math.min(1, (localT - prev.t) / dt));
      visible.push({
        x: prev.x + (p.x - prev.x) * u,
        y: prev.y + (p.y - prev.y) * u,
        w: prev.w + (p.w - prev.w) * u,
        t: localT,
      });
      break;
    }
  }
  if (visible.length < 2) return;
  drawOrganicTaperStroke(ctx, visible, { width: visible[0].w || 4, color, opacity, taper: false });
}

/**
 * Render a GuideKit `RenderFrame` or direct mark scene onto a Canvas2D context at `elapsedS`.
 */
export function renderFrameToCanvas(ctx, frame, elapsedS = 10.0, opts = {}) {
  const scale = frame.scale || 1.0;
  const dpr = opts.dpr || 1;
  const canvasW = opts.cssWidth || ctx.canvas.width / dpr;
  const canvasH = opts.cssHeight || ctx.canvas.height / dpr;
  const domTextHandled = Boolean(opts.domTextLayer);
  const accent = frame.tokens?.accent || "#3B82F6";
  const stroke = frame.tokens?.stroke || "#1E293B";
  const items = frame.items || frame.marks || [];
  let seqCursor = 0;

  // Separate ink offscreen canvas so `eraser` only removes ink (never touches webpage/whiteboard!)
  const hasEraser = items.some((m) => m.kind === "brush" && m.nib === "eraser");
  let inkCanvas = null;
  let inkCtx = ctx;
  if (hasEraser && typeof document !== "undefined") {
    inkCanvas = opts._inkCanvas || document.createElement("canvas");
    const pw = Math.max(1, Math.round(canvasW * dpr));
    const ph = Math.max(1, Math.round(canvasH * dpr));
    if (inkCanvas.width !== pw || inkCanvas.height !== ph) {
      inkCanvas.width = pw;
      inkCanvas.height = ph;
    }
    inkCtx = inkCanvas.getContext("2d");
    inkCtx.setTransform(dpr, 0, 0, dpr, 0, 0);
    inkCtx.clearRect(0, 0, canvasW, canvasH);
  }

  let activeEraserTip = null;

  for (const item of items) {
    const startS = item.start_s ?? seqCursor;
    const durS = item.duration_s ?? 0.55;
    const localT = elapsedS - startS;
    const prog = clampProgress(elapsedS, startS, durS);
    const seed = hashSeed(String(item.id || item.kind || "gk"));

    if (item.kind === "spotlight") {
      drawSpotlight(ctx, item.hole || item.bounds, {
        radius: item.radius ?? 14,
        dim: item.dim ?? 0.28,
        feather: item.feather ?? 36,
        progress: prog,
        canvasW,
        canvasH,
      });
      continue;
    }
    if (item.kind === "whiteboard") {
      drawWhiteboard(ctx, item.bounds, {
        background: item.background || "#FCFBF7",
        paper: item.paper || "dot_grid",
        title: domTextHandled ? null : item.title,
        progress: prog,
      });
      seqCursor = Math.max(seqCursor, startS + 0.32);
      continue;
    }
    if (item.kind === "marquee") {
      drawMarquee(ctx, item, Math.max(0, localT), scale, { canvasW, canvasH, skipBadgeText: domTextHandled });
      continue;
    }
    if (item.kind === "underline") {
      const rects = item.line_rects || (item.bounds ? [item.bounds] : []);
      if (rects.length > 0) {
        rects.forEach((r, idx) => {
          const segStart = startS + idx * 0.22;
          const segP = clampProgress(elapsedS, segStart, durS);
          if (segP > 0) {
            drawHandUnderline(inkCtx, r, {
              color: item.color || accent,
              width: item.width || item.stroke_width || 3.4,
              progress: segP,
              seed: seed + idx * 17,
            });
          }
        });
        seqCursor = Math.max(seqCursor, startS + 0.24);
        continue;
      }
      if (item.from && item.to) {
        if (prog > 0) {
          drawOrganicTaperStroke(inkCtx, [item.from, item.to], {
            width: item.width || item.stroke_width || 3.4,
            color: item.color || accent,
            opacity: item.opacity ?? 0.96,
            seed,
            progress: prog,
            taper: true,
          });
        }
        seqCursor = Math.max(seqCursor, startS + 0.24);
        continue;
      }
      if (!item.ink?.length) continue;
    }
    if (item.kind === "rect") {
      if (prog > 0) {
        drawHandRoundedRect(inkCtx, item.bounds, {
          strokeColor: item.color || accent,
          fillColor: item.fill || null,
          radius: item.radius ?? 18,
          strokeWidth: item.width || 2.6,
          progress: prog,
          seed,
        });
      }
      seqCursor = Math.max(seqCursor, startS + 0.28);
      continue;
    }
    if (item.kind === "arrow") {
      if (prog > 0) {
        drawArrow(inkCtx, item.from_point || item.from, item.to_point || item.to, {
          color: item.color || stroke,
          style: item.style || "hand",
          elevation: item.elevation || 0,
          width: item.width || 3,
          progress: prog,
          seed,
        });
      }
      seqCursor = Math.max(seqCursor, startS + 0.26);
      continue;
    }
    if (item.kind === "box3d") {
      if (prog > 0) {
        drawBox3d(ctx, item.bounds, {
          color: item.color || "#06B6D4",
          depthX: item.depth_x ?? 28,
          depthY: item.depth_y ?? -22,
          showAxes: item.show_axes !== false,
          label: domTextHandled ? null : item.label,
          progress: prog,
        });
      }
      seqCursor = Math.max(seqCursor, startS + 0.30);
      continue;
    }
    if (item.kind === "circle") {
      if (prog > 0) {
        const b = item.bounds;
        const c = item.center || { x: b.x + b.width * 0.5, y: b.y + b.height * 0.5 };
        const rx = item.rx ?? (b ? b.width * 0.5 : 40);
        const ry = item.ry ?? (b ? b.height * 0.5 : 40);
        drawPerspectiveCircle(inkCtx, c, rx, ry, {
          color: item.color || "#10B981",
          tilt: item.perspective_tilt || 0,
          progress: prog,
          seed,
        });
      }
      seqCursor = Math.max(seqCursor, startS + 0.30);
      continue;
    }
    if (item.kind === "callout") {
      if (localT >= 0) drawCallout(ctx, item, localT, scale, { skipLabelText: domTextHandled });
      continue;
    }
    if (item.kind === "freehand" || item.kind === "polyline") {
      const paths = item.points?.length >= 2
        ? [item.points]
        : (Array.isArray(item.segments) ? item.segments.filter((s) => s?.length >= 2) : []);
      if (paths.length > 0) {
        if (prog > 0) {
          paths.forEach((pts, idx) => {
            drawOrganicTaperStroke(inkCtx, pts, {
              width: item.width || item.stroke_width || 3.2,
              color: item.color || stroke,
              opacity: item.opacity ?? 0.96,
              seed: seed + idx * 19,
              progress: prog,
              taper: item.taper !== false,
            });
          });
        }
        seqCursor = Math.max(seqCursor, startS + 0.16);
        continue;
      }
      if (!item.ink?.length) continue;
    }
    if (item.kind === "reply") {
      if (localT >= 0) {
        const pos = item.position || item.anchor || { x: 40, y: 40 };
        const w = (item.width || 320) * scale;
        const lines = Array.isArray(item.lines) ? item.lines : (item.body ? [item.body] : []);
        const reveal = Math.min(lines.length, Math.max(1, Math.ceil(prog * Math.max(1, lines.length))));
        const pad = 12 * scale;
        const lineH = 18 * scale;
        const titleH = item.title ? 20 * scale : 0;
        const h = pad * 2 + titleH + Math.max(1, reveal) * lineH;
        const bx = Math.max(8, Math.min(canvasW - w - 8, pos.x));
        const by = Math.max(8, Math.min(canvasH - h - 8, pos.y));
        ctx.save();
        ctx.globalAlpha = Math.min(1, prog * 1.4);
        ctx.fillStyle = "rgba(18, 24, 38, 0.92)";
        ctx.strokeStyle = item.color || accent;
        ctx.lineWidth = 1.4 * scale;
        ctx.beginPath();
        ctx.roundRect(bx, by, w, h, 10 * scale);
        ctx.fill();
        ctx.stroke();
        let ty = by + pad + 12 * scale;
        if (item.title) {
          ctx.fillStyle = item.color || accent;
          ctx.font = `600 ${Math.round(13 * scale)}px system-ui, sans-serif`;
          ctx.fillText(item.title, bx + pad, ty, w - pad * 2);
          ty += titleH;
        }
        ctx.fillStyle = "#F8FAFC";
        ctx.font = `400 ${Math.round(12.5 * scale)}px system-ui, sans-serif`;
        for (let i = 0; i < reveal; i++) {
          if (lines[i]) ctx.fillText(String(lines[i]), bx + pad, ty + i * lineH, w - pad * 2);
        }
        ctx.restore();
      }
      seqCursor = Math.max(seqCursor, startS + 0.28);
      continue;
    }
    if (item.kind === "ripple") {
      if (localT >= 0) {
        const c = item.center || item.position || item.anchor;
        if (c) {
          const maxR = (item.radius || 32) * scale;
          const rings = Math.max(1, item.rings || 2);
          const col = item.color || accent;
          ctx.save();
          for (let r = 0; r < rings; r++) {
            const rp = ((localT * 1.6 + r / rings) % 1);
            ctx.globalAlpha = (1 - rp) * 0.85;
            ctx.strokeStyle = col;
            ctx.lineWidth = Math.max(1.2, (2.6 - rp * 1.4) * scale);
            ctx.beginPath();
            ctx.arc(c.x, c.y, Math.max(2, rp * maxR), 0, Math.PI * 2);
            ctx.stroke();
          }
          ctx.restore();
        }
      }
      continue;
    }
    if (item.kind === "pointer") {
      if (localT >= 0) {
        const from = item.from || item.position || item.anchor;
        const to = item.to || item.position || item.anchor || from;
        if (from && to) {
          const u = criticallyDampedEase(prog);
          const px = from.x + (to.x - from.x) * u;
          const py = from.y + (to.y - from.y) * u;
          const col = item.color || accent;
          ctx.save();
          ctx.translate(px, py);
          ctx.fillStyle = col;
          ctx.strokeStyle = "#FFFFFF";
          ctx.lineWidth = 1.6 * scale;
          ctx.beginPath();
          ctx.moveTo(0, 0);
          ctx.lineTo(0, 18 * scale);
          ctx.lineTo(5 * scale, 13.5 * scale);
          ctx.lineTo(11 * scale, 15.5 * scale);
          ctx.closePath();
          ctx.fill();
          ctx.stroke();
          ctx.restore();
        }
      }
      continue;
    }
    if (item.kind === "brush") {
      const pts = item.points || (item.segments && item.segments[0]) || [];
      if (item.nib === "chisel_highlighter") {
        if (prog > 0 && pts.length >= 2) {
          drawChiselHighlighter(inkCtx, pts, {
            width: item.width || 24,
            color: item.color || "#FACC15",
            opacity: item.opacity ?? 0.42,
            progress: prog,
            seed,
          });
        }
        seqCursor = Math.max(seqCursor, startS + 0.32);
        continue;
      }
      if (item.nib === "eraser") {
        if (prog > 0 && pts.length >= 2) {
          const clipped = clipPolylineByProgress(pts, prog);
          if (inkCanvas && clipped.length >= 2) {
            inkCtx.save();
            inkCtx.globalCompositeOperation = "destination-out";
            inkCtx.lineCap = "round";
            inkCtx.lineJoin = "round";
            inkCtx.lineWidth = item.width || 24;
            inkCtx.strokeStyle = "#000000";
            inkCtx.beginPath();
            inkCtx.moveTo(clipped[0].x, clipped[0].y);
            for (let i = 1; i < clipped.length; i++) inkCtx.lineTo(clipped[i].x, clipped[i].y);
            inkCtx.stroke();
            inkCtx.restore();
          }
          if (prog > 0.01 && prog < 0.995 && clipped.length > 0) {
            const tip = clipped[clipped.length - 1];
            activeEraserTip = { x: tip.x, y: tip.y, radius: (item.width || 24) * 0.55 };
          }
        }
        seqCursor = Math.max(seqCursor, startS + 0.35);
        continue;
      }
      if (item.nib === "felt_pen" || item.nib === "marker") {
        if (prog > 0 && pts.length >= 2) {
          drawCopicMarkerStroke(inkCtx, pts, {
            width: item.width || 11,
            color: item.color || "#EF4444",
            opacity: item.opacity ?? 0.94,
            seed,
            progress: prog,
          });
        }
        seqCursor = Math.max(seqCursor, startS + 0.28);
        continue;
      }
    }

    // Legacy compiled RenderFrame ink strokes
    const ink = item.ink || [];
    if (ink.length > 0) {
      const dur = Math.max(...ink.map((s) => (s.length ? s[s.length - 1].t : 0)), 0);
      const tLocal = elapsedS - seqCursor;
      seqCursor += dur + 0.14;
      if (tLocal < 0) continue;
      const color = item.stroke_color || item.color || item.stroke || accent;
      const alpha = item.opacity ?? 1.0;
      for (const st of ink) drawInkStroke(inkCtx, st, tLocal, color, alpha);
    }
  }

  if (inkCanvas) {
    ctx.save();
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.drawImage(inkCanvas, 0, 0);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.restore();
  }
  if (activeEraserTip) {
    drawEraserTip(ctx, activeEraserTip.x, activeEraserTip.y, activeEraserTip.radius);
  }
}

/**
 * Full interactive Retina/HiDPI Web Overlay Host (`GuideKitWebOverlay`).
 *
 * Combines:
 * - Layer 1: Full-DPI `<canvas>` (`window.devicePixelRatio`) for organic ink, Copic bristles,
 *   30° chisel highlighter, eraser, marching ants, 3D box3d, and feathered spotlight.
 * - Layer 2: Native browser DOM typography layer (`pointer-events: none`) with real
 *   ClearType/DirectWrite crisp text for margin notes (`⑩ ⑪ ⑫`), `status_pill` (with 3.6s
 *   shimmer, countdown, and real clickable `×` dismiss chips!), `callout` labels, and `marquee` badges.
 */
export class GuideKitWebOverlay {
  constructor(container, { onDismiss = null } = {}) {
    this.container = container;
    this.onDismiss = onDismiss;
    this.dismissed = new Set();
    this.scene = null;
    this.startMs = 0;
    this.rafId = 0;

    this.root = document.createElement("div");
    this.root.className = "guidekit-web-overlay";
    Object.assign(this.root.style, {
      position: "fixed",
      inset: "0",
      pointerEvents: "none",
      zIndex: "2147483000",
      overflow: "hidden",
      fontFamily: '"Microsoft YaHei UI", "PingFang SC", "Segoe UI", system-ui, sans-serif',
      WebkitFontSmoothing: "antialiased",
    });

    this.canvas = document.createElement("canvas");
    Object.assign(this.canvas.style, {
      position: "absolute",
      inset: "0",
      pointerEvents: "none",
    });
    this._inkCanvas = document.createElement("canvas");

    this.domLayer = document.createElement("div");
    Object.assign(this.domLayer.style, {
      position: "absolute",
      inset: "0",
      pointerEvents: "none",
    });

    this.root.appendChild(this.canvas);
    this.root.appendChild(this.domLayer);
    (container || document.body).appendChild(this.root);

    this._injectStyles();
    this.resize();
    this._onResize = () => this.resize();
    window.addEventListener("resize", this._onResize, { passive: true });
  }

  _injectStyles() {
    if (document.getElementById("guidekit-web-overlay-styles")) return;
    const style = document.createElement("style");
    style.id = "guidekit-web-overlay-styles";
    style.textContent = `
      @keyframes gk-shimmer {
        0% { transform: translateX(-120%); }
        100% { transform: translateX(260%); }
      }
      @keyframes gk-fade-in {
        0% { opacity: 0; transform: translateY(4px); }
        100% { opacity: 1; transform: translateY(0); }
      }
      .gk-margin-note {
        position: absolute;
        pointer-events: none;
        background: transparent;
        border: none;
        line-height: 1.52;
        letter-spacing: 0.01em;
        animation: gk-fade-in 0.28s cubic-bezier(0.22,1,0.36,1) both;
      }
      .gk-margin-note-head {
        font-size: 16px;
        font-weight: 700;
        display: flex;
        align-items: center;
        gap: 6px;
        margin-bottom: 3px;
      }
      .gk-margin-note-body {
        font-size: 15px;
        font-weight: 500;
        opacity: 0.94;
      }
      .gk-status-pill {
        position: absolute;
        display: inline-flex;
        align-items: center;
        gap: 10px;
        padding: 9px 14px;
        border-radius: 999px;
        background: rgba(15, 23, 42, 0.93);
        color: #F8FAFC;
        box-shadow: 0 10px 30px rgba(15,23,42,0.24), inset 0 1px 0 rgba(255,255,255,0.12);
        backdrop-filter: blur(12px);
        overflow: hidden;
        pointer-events: auto;
        font-size: 14px;
        font-weight: 600;
        animation: gk-fade-in 0.24s ease-out both;
      }
      .gk-status-pill-shimmer {
        position: absolute;
        inset: 0;
        width: 45%;
        background: linear-gradient(90deg, transparent, rgba(255,255,255,0.18), transparent);
        animation: gk-shimmer 3.6s linear infinite;
        pointer-events: none;
      }
      .gk-close-btn {
        pointer-events: auto;
        cursor: pointer;
        width: 22px;
        height: 22px;
        border-radius: 50%;
        border: none;
        background: rgba(255,255,255,0.16);
        color: #FFFFFF;
        font-size: 13px;
        line-height: 22px;
        text-align: center;
        transition: background 0.15s ease, transform 0.12s ease;
      }
      .gk-close-btn:hover {
        background: rgba(239,68,68,0.86);
        transform: scale(1.08);
      }
      .gk-marquee-badge {
        position: absolute;
        pointer-events: none;
        padding: 4px 11px;
        border-radius: 999px;
        background: rgba(15, 23, 42, 0.93);
        color: #FFFFFF;
        font-size: 12.5px;
        font-weight: 600;
        white-space: nowrap;
        box-shadow: 0 4px 14px rgba(15,23,42,0.22);
      }
      .gk-flow-text {
        position: absolute;
        pointer-events: none;
        white-space: pre-line;
      }
    `;
    document.head.appendChild(style);
  }

  resize() {
    const rect = this.root.getBoundingClientRect();
    const w = rect.width || window.innerWidth;
    const h = rect.height || window.innerHeight;
    const setup = setupHiDpiCanvas(this.canvas, w, h, window.devicePixelRatio || 1);
    this.ctx = setup.ctx;
    this.dpr = setup.dpr;
    this.cssWidth = setup.cssWidth;
    this.cssHeight = setup.cssHeight;
  }

  setScene(scene, { resetClock = true } = {}) {
    this.scene = scene;
    if (resetClock) {
      this.dismissed.clear();
      this.startMs = performance.now();
    }
    this._syncDomLayer();
    if (!this.rafId) this._loop();
  }

  dismissMark(id) {
    if (this.dismissed.has(id)) return;
    this.dismissed.add(id);
    this._syncDomLayer();
    this.onDismiss?.(id);
  }

  clear() {
    this.scene = null;
    this.dismissed.clear();
    this.domLayer.innerHTML = "";
    if (this.ctx) this.ctx.clearRect(0, 0, this.cssWidth, this.cssHeight);
  }

  destroy() {
    if (this.rafId) cancelAnimationFrame(this.rafId);
    window.removeEventListener("resize", this._onResize);
    this.root.remove();
  }

  _activeItems() {
    if (!this.scene) return [];
    return (this.scene.items || this.scene.marks || []).filter((m) => !this.dismissed.has(m.id));
  }

  _syncDomLayer() {
    this.domLayer.innerHTML = "";
    for (const item of this._activeItems()) {
      if (item.kind === "note" && item.appearance === "margin") {
        const el = document.createElement("div");
        el.className = "gk-margin-note";
        el.dataset.gkMarkId = item.id;
        const col = resolveColor(item.color, "#EA8C35");
        Object.assign(el.style, {
          left: `${Math.round(item.x)}px`,
          top: `${Math.round(item.y)}px`,
          width: `${Math.round(item.width || 310)}px`,
          color: col,
          animationDelay: `${item.start_s ?? 0}s`,
        });
        const badge = item.badge_number ? circledBadge(item.badge_number) : "";
        if (item.heading) {
          const hd = document.createElement("div");
          hd.className = "gk-margin-note-head";
          hd.textContent = badge ? `${badge} ${item.heading}` : item.heading;
          el.appendChild(hd);
        }
        if (item.body) {
          const bd = document.createElement("div");
          bd.className = "gk-margin-note-body";
          bd.textContent = !item.heading && badge ? `${badge} ${item.body}` : item.body;
          el.appendChild(bd);
        }
        this.domLayer.appendChild(el);
      } else if (item.kind === "status_pill") {
        const el = document.createElement("div");
        el.className = "gk-status-pill";
        el.dataset.gkMarkId = item.id;
        const col = resolveColor(item.color, item.variant === "pause_confirm" ? "#F59E0B" : item.variant === "notice" ? "#EF4444" : "#38BDF8");
        Object.assign(el.style, {
          left: `${Math.round(item.x)}px`,
          top: `${Math.round(item.y)}px`,
          border: `1.5px solid ${rgbaCss(col, 0.72)}`,
        });
        if (item.variant === "working") {
          const sh = document.createElement("div");
          sh.className = "gk-status-pill-shimmer";
          el.appendChild(sh);
        }
        const dot = document.createElement("span");
        Object.assign(dot.style, {
          width: "9px",
          height: "9px",
          borderRadius: "50%",
          background: col,
          boxShadow: `0 0 8px ${col}`,
          flexShrink: "0",
        });
        el.appendChild(dot);

        const textWrap = document.createElement("div");
        const title = document.createElement("div");
        title.textContent = item.title;
        textWrap.appendChild(title);
        if (item.detail) {
          const det = document.createElement("div");
          det.textContent = item.detail;
          Object.assign(det.style, { fontSize: "12px", color: col, fontWeight: "500", marginTop: "1px" });
          textWrap.appendChild(det);
        }
        el.appendChild(textWrap);

        if (item.dismissible !== false) {
          const btn = document.createElement("button");
          btn.type = "button";
          btn.className = "gk-close-btn";
          btn.title = "关闭标注";
          btn.setAttribute("aria-label", `Dismiss ${item.id}`);
          btn.dataset.gkCloseFor = item.id;
          btn.textContent = "×";
          btn.addEventListener("click", (ev) => {
            ev.stopPropagation();
            this.dismissMark(item.id);
          });
          el.appendChild(btn);
        }
        this.domLayer.appendChild(el);
      } else if (item.kind === "marquee" && (item.label || item.size_badge)) {
        const b = item.bounds;
        const dim = `${Math.round(b.width)}×${Math.round(b.height)}`;
        const txt = item.label && item.size_badge !== false ? `${item.label}  ${dim}` : item.label || dim;
        const el = document.createElement("div");
        el.className = "gk-marquee-badge";
        el.dataset.gkMarkId = item.id;
        const col = resolveColor(item.color, "#3B82F6");
        el.textContent = txt;
        Object.assign(el.style, {
          left: `${Math.max(8, Math.round(b.x))}px`,
          top: `${Math.max(8, Math.round(b.y - 32))}px`,
          border: `1.2px solid ${col}`,
        });
        this.domLayer.appendChild(el);
      } else if (item.kind === "callout" && item.label) {
        const badge = item.badge_center || item.anchor;
        const col = resolveColor(item.color, "#3B82F6");
        const el = document.createElement("div");
        el.className = "gk-marquee-badge";
        el.dataset.gkMarkId = item.id;
        el.textContent = item.label;
        Object.assign(el.style, {
          left: item.placement === "left" ? `${Math.round(badge.x - 196)}px` : `${Math.round(badge.x + 22)}px`,
          top: `${Math.round(badge.y - 13)}px`,
          border: `1.2px solid ${col}`,
        });
        this.domLayer.appendChild(el);
      } else if (item.kind === "text") {
        const el = document.createElement("div");
        el.className = "gk-flow-text";
        el.dataset.gkMarkId = item.id;
        const isHand = item.font === "handwriting";
        Object.assign(el.style, {
          left: `${Math.round(item.position.x)}px`,
          top: `${Math.round(item.position.y)}px`,
          width: item.max_width ? `${Math.round(item.max_width)}px` : "auto",
          color: resolveColor(item.color, "#0F172A"),
          fontSize: `${item.font_size || 18}px`,
          fontWeight: item.emphasized ? "700" : "500",
          textAlign: item.align || "left",
          lineHeight: "1.45",
          fontFamily: isHand
            ? '"YouYuan", "KaiTi", "Comic Sans MS", "Segoe Print", cursive'
            : '"Microsoft YaHei UI", "PingFang SC", "Segoe UI", system-ui, sans-serif',
        });
        el.textContent = item.text;
        this.domLayer.appendChild(el);
      }
    }
  }

  _loop() {
    this.rafId = requestAnimationFrame(() => {
      this.rafId = 0;
      if (!this.scene || !this.ctx) return;
      const elapsedS = (performance.now() - this.startMs) / 1000;
      this.ctx.clearRect(0, 0, this.cssWidth, this.cssHeight);
      renderFrameToCanvas(
        this.ctx,
        { ...this.scene, items: this._activeItems() },
        elapsedS,
        { dpr: this.dpr, cssWidth: this.cssWidth, cssHeight: this.cssHeight, domTextLayer: true, _inkCanvas: this._inkCanvas }
      );
      this._loop();
    });
  }
}

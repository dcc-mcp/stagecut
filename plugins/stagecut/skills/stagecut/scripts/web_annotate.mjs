#!/usr/bin/env node
/**
 * StageCut × GuideKit Real-Web DOM-Recognized Annotation & Walkthrough Recorder.
 *
 * Lets any AI agent capture a REAL live webpage (GitHub repos, docs, SaaS apps,
 * web canvases) with crisp 2K HiDPI (1:1 pixel mapping inside StageCut 2560×1440
 * Studio Backdrop), exact DOM element & text-range recognition (`Range.getClientRects()`),
 * non-darkening 30° chisel highlighters, hand-drawn underlines, outward-only DOM
 * marquees/lassos (zero icon slicing), collision-free Chinese/multilingual margin notes,
 * smooth ease-in-out scrolling, and human-eye-paced reading rhythm.
 *
 * Usage:
 *   node web_annotate.mjs plan.json -o raw_2k.mp4 [--focus-track focus.json] [--screenplay screenplay.json] [--json]
 *
 * Zero external npm dependencies (uses Node 22+ built-in WebSocket + local Edge/Chrome + ffmpeg).
 */

import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import { spawn, execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const SDK_DIR = path.join(__dirname, "guidekit-sdk");

function parseArgs(argv) {
  const out = {
    planPath: null,
    outputMp4: null,
    focusTrackPath: null,
    screenplayPath: null,
    browserBin: process.env.STAGECUT_BROWSER_BIN || null,
    ffmpegBin: process.env.FFMPEG_BIN || null,
    json: false,
    dryRun: false,
    reviewDir: null,
  };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "-o" || a === "--output") out.outputMp4 = argv[++i];
    else if (a === "--focus-track") out.focusTrackPath = argv[++i];
    else if (a === "--screenplay") out.screenplayPath = argv[++i];
    else if (a === "--browser") out.browserBin = argv[++i];
    else if (a === "--ffmpeg") out.ffmpegBin = argv[++i];
    else if (a === "--review-dir") out.reviewDir = argv[++i];
    else if (a === "--json") out.json = true;
    else if (a === "--dry-run") out.dryRun = true;
    else if (a === "-h" || a === "--help") {
      console.log(`Usage: node web_annotate.mjs <plan.json> -o <out.mp4> [options]
Options:
  --focus-track <path>   Write StageCut auto-camera v1 focus track JSON from exact DOM rects
  --screenplay <path>    Write ready-to-lint StageCut 2K Studio Backdrop screenplay JSON
  --review-dir <dir>     Save key-act PNG snapshots during capture for visual inspection
  --browser <path>       Explicit Edge/Chrome/Chromium executable path
  --ffmpeg <path>        Explicit ffmpeg executable path
  --dry-run              Validate plan and resolve DOM anchors without encoding video
  --json                 Emit machine-readable JSON summary to stdout`);
      process.exit(0);
    } else if (!out.planPath) {
      out.planPath = a;
    } else {
      throw new Error(`Unknown argument: ${a}`);
    }
  }
  if (!out.planPath) throw new Error("Missing <plan.json> argument");
  if (!out.dryRun && !out.outputMp4) throw new Error("Missing -o <out.mp4> argument");
  return out;
}

function findBrowser(explicit) {
  if (explicit && fs.existsSync(explicit)) return explicit;
  const candidates =
    process.platform === "win32"
      ? [
          "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
          "C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe",
          "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
          "C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe",
        ]
      : process.platform === "darwin"
        ? [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
          ]
        : ["/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser", "/usr/bin/microsoft-edge"];
  for (const c of candidates) {
    if (fs.existsSync(c)) return c;
  }
  throw new Error("No Chromium/Edge/Chrome executable found; pass --browser or set STAGECUT_BROWSER_BIN");
}

function findFfmpeg(explicit) {
  if (explicit && fs.existsSync(explicit)) return explicit;
  if (process.platform === "win32" && process.env.LOCALAPPDATA) {
    const winget = path.join(process.env.LOCALAPPDATA, "Microsoft", "WinGet", "Links", "ffmpeg.exe");
    if (fs.existsSync(winget)) return winget;
  }
  try {
    execFileSync("ffmpeg", ["-version"], { stdio: "ignore" });
    return "ffmpeg";
  } catch {
    throw new Error("ffmpeg not found on PATH; pass --ffmpeg or set FFMPEG_BIN");
  }
}

function stripImportsExports(src) {
  return src
    .replace(/^\s*import\s+[\s\S]*?from\s+["'][^"']+["'];?\s*$/gm, "")
    .replace(/^\s*export\s*\{[\s\S]*?\}\s*(?:from\s+["'][^"']+["'])?;?\s*$/gm, "")
    .replace(/\bexport\s+(?=(?:async\s+)?(?:function|const|let|var|class)\b)/g, "");
}

function loadSdkBundle() {
  const files = ["index.mjs", "dom.mjs", "canvas.mjs"];
  for (const f of files) {
    const full = path.join(SDK_DIR, f);
    if (!fs.existsSync(full)) {
      throw new Error(`Missing bundled GuideKit Web SDK file: ${full}`);
    }
  }
  return files.map((f) => stripImportsExports(fs.readFileSync(path.join(SDK_DIR, f), "utf8"))).join("\n\n");
}

async function pickFreePort() {
  const net = await import("node:net");
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.listen(0, "127.0.0.1", () => {
      const addr = srv.address();
      const port = typeof addr === "object" && addr ? addr.port : 19225;
      srv.close(() => resolve(port));
    });
    srv.on("error", reject);
  });
}

function normalizePlan(raw) {
  if (!raw || typeof raw.url !== "string" || !raw.url.trim()) {
    throw new Error("Plan requires a non-empty `url`");
  }
  if (!Array.isArray(raw.acts) || raw.acts.length === 0) {
    throw new Error("Plan requires a non-empty `acts` array");
  }
  const viewport = {
    width: Math.round(raw.viewport?.width ?? 1653),
    height: Math.round(raw.viewport?.height ?? 907),
    dpr: Number(raw.viewport?.dpr ?? 1.5),
  };
  const outW = Math.round(raw.output_size?.[0] ?? Math.floor((viewport.width * viewport.dpr) / 2) * 2);
  const outH = Math.round(raw.output_size?.[1] ?? Math.floor((viewport.height * viewport.dpr) / 2) * 2);
  const fps = Math.max(15, Math.min(60, Math.round(raw.fps ?? 30)));
  const theme = raw.theme === "dark" ? "dark" : "light";
  const marginX = raw.margin_x ?? null;
  const marginWidth = raw.margin_width ?? null;

  // Compute absolute story timestamps for each act
  let cursorMs = 0;
  const acts = raw.acts.map((act, idx) => {
    const scrollMs = idx === 0 ? 0 : Math.max(0, Math.round(act.scroll_ms ?? 1200));
    const holdMs = Math.max(1200, Math.round(act.hold_ms ?? 6500));
    const scrollStartMs = cursorMs;
    const actStartMs = cursorMs + scrollMs;
    const actEndMs = actStartMs + holdMs;
    cursorMs = actEndMs;
    return {
      ...act,
      index: idx,
      scrollStartMs,
      actStartMs,
      actEndMs,
      scrollMs,
      holdMs,
      marks: Array.isArray(act.marks) ? act.marks : [],
    };
  });

  return {
    url: raw.url,
    theme,
    viewport,
    outputSize: [outW, outH],
    fps,
    marginX,
    marginWidth,
    backdropPreset: raw.backdrop_preset || "dusk",
    backdropPadding: Math.round(raw.backdrop_padding ?? 40),
    acts,
    totalDurationMs: cursorMs,
  };
}

function buildInjectedController(sdkBundle, plan) {
  const planJson = JSON.stringify(plan);
  return `(() => {
${sdkBundle}

  const PLAN = ${planJson};

  function easeInOutCubic(u) {
    const t = Math.max(0, Math.min(1, u));
    return t < 0.5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2;
  }
  function lerp(a, b, u) { return a + (b - a) * u; }
  function fadeIn(t, start, dur = 0.42) { return t <= start ? 0 : easeInOutCubic((t - start) / dur); }
  function fadeOut(t, start, dur = 0.32) { return t <= start ? 1 : 1 - easeInOutCubic((t - start) / dur); }

  function findElement(selector, textContains) {
    if (!selector) return null;
    const list = Array.from(document.querySelectorAll(selector));
    if (!textContains) return list[0] || null;
    return list.find((el) => (el.innerText || el.textContent || "").includes(textContains)) || list[0] || null;
  }

  function docTop(el) {
    return el ? Math.round(el.getBoundingClientRect().top + window.scrollY) : 0;
  }

  // Resolve scroll target for every act from live DOM
  window.scrollTo(0, 0);
  const actScrollY = PLAN.acts.map((act, idx) => {
    if (typeof act.scroll_y === "number") return Math.max(0, Math.round(act.scroll_y));
    if (act.scroll_to) {
      const el = findElement(act.scroll_to.selector, act.scroll_to.text_contains);
      const off = Number(act.scroll_to.offset_y ?? -120);
      return Math.max(0, docTop(el) + off);
    }
    return idx === 0 ? 0 : 0;
  });

  // Auto-detect clean right margin when not explicitly specified
  function detectMarginX() {
    if (typeof PLAN.marginX === "number") return PLAN.marginX;
    const main = document.querySelector("article.markdown-body, .markdown-body, main article, main");
    if (main) {
      const r = main.getBoundingClientRect();
      if (r.right < window.innerWidth - 320) return Math.round(r.right + 44);
    }
    return Math.round(window.innerWidth * 0.68);
  }
  const MARGIN_X = detectMarginX();
  const MARGIN_W = typeof PLAN.marginWidth === "number"
    ? PLAN.marginWidth
    : Math.max(260, Math.min(480, window.innerWidth - MARGIN_X - 34));

  // Mount deterministic HiDPI canvas + native browser crisp typography layer
  const root = document.createElement("div");
  root.id = "stagecut-guidekit-web-overlay";
  Object.assign(root.style, {
    position: "fixed",
    inset: "0",
    pointerEvents: "none",
    zIndex: "2147483000",
    overflow: "hidden",
    fontFamily: '"Microsoft YaHei UI", "PingFang SC", "Segoe UI", system-ui, sans-serif',
    WebkitFontSmoothing: "antialiased",
  });
  const canvas = document.createElement("canvas");
  Object.assign(canvas.style, { position: "absolute", inset: "0", pointerEvents: "none" });
  const inkCanvas = document.createElement("canvas");
  const domLayer = document.createElement("div");
  Object.assign(domLayer.style, { position: "absolute", inset: "0", pointerEvents: "none" });
  root.appendChild(canvas);
  root.appendChild(domLayer);
  document.body.appendChild(root);

  const setup = setupHiDpiCanvas(canvas, window.innerWidth, window.innerHeight, window.devicePixelRatio || PLAN.viewport.dpr);
  const ctx = setup.ctx;
  const dpr = setup.dpr;

  function rectOf(el, pad = 0) {
    if (!el) return null;
    const b = el.getBoundingClientRect();
    if (b.width <= 0 || b.height <= 0) return null;
    return expandBounds({ x: b.left, y: b.top, width: b.width, height: b.height }, pad);
  }

  function makeNoteCard({ x, y, width, badge, heading, body, color, alpha, frosted = false }) {
    if (alpha <= 0.01) return;
    const col = resolveColor(color, "#EA8C35");
    const el = document.createElement("div");
    Object.assign(el.style, {
      position: "absolute",
      left: Math.round(x) + "px",
      top: Math.round(y) + "px",
      width: Math.round(width) + "px",
      opacity: alpha.toFixed(3),
      transform: "translateY(" + ((1 - alpha) * 7).toFixed(1) + "px)",
      color: col,
      lineHeight: "1.52",
      padding: frosted ? "11px 15px" : "2px 0",
      borderRadius: frosted ? "12px" : "0",
      background: frosted ? (PLAN.theme === "dark" ? "rgba(15,23,42,0.92)" : "rgba(255,255,255,0.94)") : "transparent",
      border: frosted ? "1.5px solid " + col + "55" : "none",
      boxShadow: frosted ? "0 8px 26px rgba(15,23,42,0.12)" : "none",
    });
    const hd = document.createElement("div");
    Object.assign(hd.style, { fontSize: "16px", fontWeight: "700", marginBottom: "4px", letterSpacing: "0.01em" });
    hd.textContent = badge ? (circledBadge(badge) + " " + heading) : heading;
    const bd = document.createElement("div");
    Object.assign(bd.style, {
      fontSize: "14.5px",
      fontWeight: "500",
      opacity: "0.94",
      color: frosted ? (PLAN.theme === "dark" ? "#E2E8F0" : "#1E293B") : col,
    });
    bd.textContent = body || "";
    el.appendChild(hd);
    if (body) el.appendChild(bd);
    domLayer.appendChild(el);
  }

  function makeMarqueeBadge(bounds, label, color, alpha = 1, pos = "top-left") {
    if (alpha <= 0.01 || !label) return;
    const col = resolveColor(color, "#3B82F6");
    const el = document.createElement("div");
    el.textContent = label + "  " + Math.round(bounds.width) + "×" + Math.round(bounds.height);
    const style = {
      position: "absolute",
      padding: "4px 11px",
      borderRadius: "999px",
      background: "rgba(15,23,42,0.93)",
      color: "#FFFFFF",
      border: "1.2px solid " + col,
      fontSize: "12px",
      fontWeight: "600",
      whiteSpace: "nowrap",
      opacity: alpha.toFixed(3),
      boxShadow: "0 4px 14px rgba(15,23,42,0.2)",
    };
    if (pos === "bottom-right") {
      style.right = Math.max(8, Math.round(window.innerWidth - (bounds.x + bounds.width))) + "px";
      style.top = Math.round(bounds.y + bounds.height + 7) + "px";
    } else if (pos === "top-right") {
      style.right = Math.max(8, Math.round(window.innerWidth - (bounds.x + bounds.width))) + "px";
      style.top = Math.max(8, Math.round(bounds.y - 31)) + "px";
    } else if (pos === "left-margin") {
      style.right = Math.round(window.innerWidth - bounds.x + 10) + "px";
      style.top = Math.round(bounds.y + 8) + "px";
      style.whiteSpace = "normal";
      style.maxWidth = "164px";
      style.textAlign = "right";
      style.lineHeight = "1.35";
      style.borderRadius = "10px";
    } else {
      style.left = Math.max(8, Math.round(bounds.x)) + "px";
      style.top = Math.max(8, Math.round(bounds.y - 31)) + "px";
    }
    Object.assign(el.style, style);
    domLayer.appendChild(el);
  }

  function makeStatusPill({ x, y, title, detail, color, t, alpha, clickPulse = 0 }) {
    if (alpha <= 0.01) return;
    const col = resolveColor(color, "#38BDF8");
    const el = document.createElement("div");
    Object.assign(el.style, {
      position: "absolute",
      left: Math.round(x) + "px",
      top: Math.round(y) + "px",
      display: "inline-flex",
      alignItems: "center",
      gap: "10px",
      padding: "9px 14px",
      borderRadius: "999px",
      background: "rgba(15,23,42,0.93)",
      color: "#F8FAFC",
      border: "1.5px solid " + col + "AA",
      boxShadow: "0 10px 28px rgba(15,23,42,0.24)",
      overflow: "hidden",
      opacity: alpha.toFixed(3),
      fontSize: "13.5px",
      fontWeight: "600",
    });
    const phase = (t % 3.6) / 3.6;
    const sh = document.createElement("div");
    Object.assign(sh.style, {
      position: "absolute",
      top: "0", bottom: "0", width: "44%",
      left: (-45 + phase * 190).toFixed(1) + "%",
      background: "linear-gradient(90deg, transparent, rgba(255,255,255,0.20), transparent)",
    });
    el.appendChild(sh);
    const dot = document.createElement("span");
    Object.assign(dot.style, { width: "9px", height: "9px", borderRadius: "50%", background: col, boxShadow: "0 0 8px " + col, flexShrink: "0" });
    el.appendChild(dot);
    const wrap = document.createElement("div");
    const tEl = document.createElement("div"); tEl.textContent = title;
    wrap.appendChild(tEl);
    if (detail) {
      const dEl = document.createElement("div");
      dEl.textContent = detail;
      Object.assign(dEl.style, { fontSize: "11.5px", color: col, fontWeight: "500", marginTop: "1px" });
      wrap.appendChild(dEl);
    }
    el.appendChild(wrap);
    const btn = document.createElement("div");
    btn.textContent = "×";
    Object.assign(btn.style, {
      width: "22px", height: "22px", borderRadius: "50%",
      background: clickPulse > 0 ? "rgba(239,68,68,0.92)" : "rgba(255,255,255,0.16)",
      color: "#FFFFFF", fontSize: "13px", lineHeight: "22px", textAlign: "center",
    });
    el.appendChild(btn);
    domLayer.appendChild(el);
  }

  function computeScrollY(tMs) {
    for (let i = 0; i < PLAN.acts.length; i++) {
      const act = PLAN.acts[i];
      if (tMs < act.actStartMs) {
        const prevY = i > 0 ? actScrollY[i - 1] : 0;
        const u = act.scrollMs > 0 ? (tMs - act.scrollStartMs) / act.scrollMs : 1;
        return lerp(prevY, actScrollY[i], easeInOutCubic(u));
      }
      if (tMs <= act.actEndMs) return actScrollY[i];
    }
    return actScrollY[actScrollY.length - 1] || 0;
  }

  // Collect exact physical-pixel focus track regions across all acts for stagecut auto-camera --focus-track
  function collectFocusTrack() {
    const out = [];
    const [outW, outH] = PLAN.outputSize;
    for (let i = 0; i < PLAN.acts.length; i++) {
      const act = PLAN.acts[i];
      window.scrollTo(0, actScrollY[i]);
      let minX = outW, minY = outH, maxX = 0, maxY = 0;
      const includeCss = (r) => {
        if (!r) return;
        minX = Math.min(minX, Math.max(0, r.x * dpr));
        minY = Math.min(minY, Math.max(0, r.y * dpr));
        maxX = Math.max(maxX, Math.min(outW, (r.x + r.width) * dpr));
        maxY = Math.max(maxY, Math.min(outH, (r.y + r.height) * dpr));
      };
      for (const m of act.marks) {
        if (m.kind === "margin_note") {
          const el = findElement(m.anchor_selector, m.anchor_text);
          const er = rectOf(el);
          const ny = typeof m.y === "number" ? m.y : (er ? er.y : 160);
          includeCss({ x: MARGIN_X, y: ny, width: MARGIN_W, height: m.height ?? 96 });
        } else if (m.selectors) {
          for (const sel of m.selectors) includeCss(rectOf(document.querySelector(sel), m.padding ?? 8));
        } else if (m.selector) {
          includeCss(rectOf(findElement(m.selector, m.text_contains || m.text), m.padding ?? 8));
        }
      }
      if (maxX > minX + 16 && maxY > minY + 16) {
        out.push({
          start_ms: Math.min(act.actEndMs - 200, act.actStartMs + 400),
          end_ms: Math.max(act.actStartMs + 600, act.actEndMs - 200),
          rect: {
            x: Math.round(minX),
            y: Math.round(minY),
            width: Math.round(maxX - minX),
            height: Math.round(maxY - minY),
          },
        });
      }
    }
    window.scrollTo(0, 0);
    return out;
  }

  window.__gkStepTo = (tSec) => {
    const tMs = tSec * 1000;
    window.scrollTo(0, Math.round(computeScrollY(tMs)));
    ctx.clearRect(0, 0, window.innerWidth, window.innerHeight);
    domLayer.innerHTML = "";

    const activeAct = PLAN.acts.find((a) => tMs >= a.actStartMs - 150 && tMs <= a.actEndMs + 150);
    if (!activeAct) return;
    const localMs = tMs - activeAct.actStartMs;
    const localS = localMs / 1000;
    const actFade =
      (localMs < 250 ? fadeIn(localS, -0.1, 0.3) : 1) *
      (tMs > activeAct.actEndMs - 320 && activeAct.index < PLAN.acts.length - 1
        ? fadeOut(tSec, (activeAct.actEndMs - 320) / 1000, 0.32)
        : 1);

    if (activeAct.status_pill) {
      const sp = activeAct.status_pill;
      const dismissMs = activeAct.dismiss_pill_at_ms;
      const pillAlpha =
        typeof dismissMs === "number" && localMs >= dismissMs
          ? fadeOut(localS, dismissMs / 1000, 0.28)
          : fadeIn(localS, 0.1, 0.35);
      const clickPulse =
        typeof dismissMs === "number" && localMs >= dismissMs - 260 && localMs <= dismissMs + 80 ? 1 : 0;
      makeStatusPill({
        x: MARGIN_X,
        y: window.innerHeight - 76,
        title: sp.title,
        detail: sp.detail,
        color: sp.color || "#38BDF8",
        t: tSec,
        alpha: pillAlpha,
        clickPulse,
      });
    }

    const items = [];
    const pendingMarginNotes = [];

    for (let i = 0; i < activeAct.marks.length; i++) {
      const m = activeAct.marks[i];
      const startS = (m.at_ms ?? 300) / 1000;
      const durS = (m.duration_ms ?? 850) / 1000;
      if (localS < startS) continue;

      if (m.kind === "underline") {
        const el = findElement(m.selector, m.text_contains || m.text);
        const rects = el && m.text ? resolveTextRangeRects(el, m.text) : (el ? [rectOf(el)] : []);
        if (rects.length > 0) {
          items.push({ kind: "underline", id: "m-" + i, line_rects: rects, color: m.color || "#EA8C35", width: m.width || 3.4, start_s: startS, duration_s: durS });
        }
      } else if (m.kind === "chisel_highlighter") {
        const el = findElement(m.selector, m.text_contains || m.text);
        const rects = el && m.text ? resolveTextRangeRects(el, m.text) : (el ? [rectOf(el)] : []);
        rects.forEach((r, ri) => {
          items.push({
            kind: "brush",
            id: "ch-" + i + "-" + ri,
            nib: "chisel_highlighter",
            points: [{ x: r.x - 4, y: r.y + r.height * 0.54 }, { x: r.x + r.width + 6, y: r.y + r.height * 0.54 }],
            color: m.color || "#FACC15",
            width: Math.round(r.height + 6),
            opacity: m.opacity ?? 0.42,
            start_s: startS + ri * 0.28,
            duration_s: durS,
          });
        });
      } else if (m.kind === "marquee") {
        const el = findElement(m.selector, m.text_contains);
        const b = rectOf(el, m.padding ?? 7);
        if (b) {
          items.push({ kind: "marquee", id: "mq-" + i, bounds: b, color: m.color || "#2563EB", marching_ants: true, handles: m.handles !== false, drag_sweep: true, radius: m.radius ?? 10, start_s: startS });
          makeMarqueeBadge(b, m.label, m.color || "#2563EB", fadeIn(localS, startS + 0.15, 0.3) * actFade, m.badge_pos || "top-left");
        }
      } else if (m.kind === "lasso") {
        const els = (m.selectors || [m.selector]).map((s) => findElement(s, m.text_contains)).filter(Boolean);
        const rects = els.map((e) => rectOf(e)).filter(Boolean);
        if (rects.length > 0) {
          const union = expandBounds({
            x: Math.min(...rects.map((r) => r.x)),
            y: Math.min(...rects.map((r) => r.y)),
            width: Math.max(...rects.map((r) => r.x + r.width)) - Math.min(...rects.map((r) => r.x)),
            height: Math.max(...rects.map((r) => r.y + r.height)) - Math.min(...rects.map((r) => r.y)),
          }, m.padding ?? 7);
          const poly = resolveLassoPolygonForElement(union, { padding: 0, chamfer: m.chamfer ?? 14, samplesPerEdge: 6 });
          items.push({ kind: "marquee", id: "ls-" + i, bounds: union, points: poly, color: m.color || "#EA8C35", marching_ants: true, handles: false, drag_sweep: false, start_s: startS });
          makeMarqueeBadge(union, m.label, m.color || "#EA8C35", fadeIn(localS, startS + 0.15, 0.3) * actFade, m.badge_pos || "left-margin");
        }
      } else if (m.kind === "box3d") {
        const el = findElement(m.selector, m.text_contains);
        const b = rectOf(el, m.padding ?? 8);
        if (b) {
          items.push({ kind: "box3d", id: "b3d-" + i, bounds: b, color: m.color || "#06B6D4", show_axes: m.show_axes !== false, label: m.label, start_s: startS, duration_s: durS });
        }
      } else if (m.kind === "margin_note") {
        const el = findElement(m.anchor_selector, m.anchor_text);
        const er = rectOf(el);
        const desiredY = typeof m.y === "number" ? m.y : (er ? er.y - 4 : 160);
        pendingMarginNotes.push({
          ...m,
          anchorRect: er,
          desiredY,
          height: m.height ?? 92,
          alpha: fadeIn(localS, startS, 0.45) * actFade,
          startS,
        });
      }
    }

    if (pendingMarginNotes.length > 0) {
      const placed = layoutMarginNotes(pendingMarginNotes, {
        marginX: MARGIN_X,
        marginWidth: MARGIN_W,
        viewportHeight: window.innerHeight,
        topPadding: 96,
        bottomPadding: 94,
        minGap: 18,
      });
      placed.forEach((n, idx) => {
        if (n.arrow && n.anchorRect) {
          items.push({
            kind: "arrow",
            id: "mn-arr-" + idx,
            from: { x: n.anchorRect.x + n.anchorRect.width + 10, y: n.anchorRect.y + n.anchorRect.height * 0.5 },
            to: { x: n.x - 14, y: n.y + 24 },
            color: n.color || "#2563EB",
            style: "hand",
            width: 2.6,
            start_s: Math.max(0, n.startS - 0.25),
            duration_s: 0.45,
          });
        }
        makeNoteCard({
          x: n.x,
          y: n.y,
          width: n.width,
          badge: n.badge,
          heading: n.heading,
          body: n.body,
          color: n.color,
          alpha: n.alpha,
          frosted: Boolean(n.frosted),
        });
      });
    }

    renderFrameToCanvas(
      ctx,
      { scale: 1.0, items },
      localS,
      { dpr, cssWidth: window.innerWidth, cssHeight: window.innerHeight, domTextLayer: true, _inkCanvas: inkCanvas }
    );
  };

  return {
    title: document.title,
    url: location.href,
    marginX: MARGIN_X,
    marginWidth: MARGIN_W,
    actScrollY,
    focusTargets: collectFocusTrack(),
  };
})()`;
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  const rawPlan = JSON.parse(fs.readFileSync(args.planPath, "utf8"));
  const plan = normalizePlan(rawPlan);
  const browserBin = findBrowser(args.browserBin);
  const ffmpegBin = args.dryRun ? null : findFfmpeg(args.ffmpegBin);
  const sdkBundle = loadSdkBundle();
  const port = await pickFreePort();
  const profileDir = fs.mkdtempSync(path.join(os.tmpdir(), "stagecut-web-annotate-"));

  const child = spawn(
    browserBin,
    [
      "--headless=new",
      `--user-data-dir=${profileDir}`,
      "--force-color-profile=srgb",
      `--remote-debugging-port=${port}`,
      `--window-size=${plan.viewport.width},${plan.viewport.height}`,
      `--force-device-scale-factor=${plan.viewport.dpr}`,
      "--no-first-run",
      "--disable-sync",
      "--disable-extensions",
      "about:blank",
    ],
    { stdio: "ignore", windowsHide: true }
  );

  let ws = null;
  try {
    let page = null;
    for (let i = 0; i < 60; i++) {
      await new Promise((r) => setTimeout(r, 200));
      try {
        const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
        page = list.find((t) => t.type === "page");
        if (page) break;
      } catch {}
    }
    if (!page) throw new Error("Timed out waiting for headless browser CDP endpoint");

    ws = new WebSocket(page.webSocketDebuggerUrl);
    await new Promise((res, rej) => {
      ws.onopen = res;
      ws.onerror = rej;
    });

    let seq = 1;
    const cdp = (method, params = {}, timeoutMs = 30000) =>
      new Promise((resolve, reject) => {
        if (!ws || ws.readyState !== WebSocket.OPEN) {
          reject(new Error(`${method}: CDP WebSocket is not open`));
          return;
        }
        const id = seq++;
        let settled = false;
        const finish = (fn, val) => {
          if (settled) return;
          settled = true;
          clearTimeout(timer);
          ws.removeEventListener("message", onMsg);
          ws.removeEventListener("close", onClose);
          ws.removeEventListener("error", onErr);
          fn(val);
        };
        const onMsg = (ev) => {
          const m = JSON.parse(ev.data);
          if (m.id === id) {
            if (m.error) finish(reject, new Error(`${method}: ${m.error.message}`));
            else finish(resolve, m.result);
          }
        };
        const onClose = () => finish(reject, new Error(`${method}: CDP WebSocket closed`));
        const onErr = (ev) => finish(reject, new Error(`${method}: CDP WebSocket error (${ev?.message || "disconnected"})`));
        const timer = setTimeout(() => finish(reject, new Error(`${method}: timed out after ${timeoutMs}ms`)), timeoutMs);
        ws.addEventListener("message", onMsg);
        ws.addEventListener("close", onClose);
        ws.addEventListener("error", onErr);
        try {
          ws.send(JSON.stringify({ id, method, params }));
        } catch (err) {
          finish(reject, err);
        }
      });

    await cdp("Page.enable");
    await cdp("Runtime.enable");
    await cdp("Emulation.setEmulatedMedia", {
      features: [{ name: "prefers-color-scheme", value: plan.theme }],
    });
    await cdp("Emulation.setDeviceMetricsOverride", {
      width: plan.viewport.width,
      height: plan.viewport.height,
      deviceScaleFactor: plan.viewport.dpr,
      mobile: false,
    });

    const loaded = new Promise((resolve) => {
      const onMsg = (ev) => {
        const m = JSON.parse(ev.data);
        if (m.method === "Page.loadEventFired") {
          ws.removeEventListener("message", onMsg);
          resolve();
        }
      };
      ws.addEventListener("message", onMsg);
    });
    await cdp("Page.navigate", { url: plan.url });
    await Promise.race([loaded, new Promise((r) => setTimeout(r, 15000))]);
    await new Promise((r) => setTimeout(r, 1200));

    await cdp("Runtime.evaluate", {
      awaitPromise: true,
      expression: `(async () => {
        if (${JSON.stringify(plan.theme)} === "light") {
          document.documentElement.setAttribute("data-color-mode", "light");
          document.documentElement.setAttribute("data-light-theme", "light");
        }
        const st = document.createElement("style");
        st.textContent = "html::-webkit-scrollbar{width:0!important}html{scrollbar-width:none!important;scroll-behavior:auto!important}";
        document.head.appendChild(st);
        const imgs = Array.from(document.images);
        await Promise.all(imgs.map((img) => img.complete ? Promise.resolve() : new Promise((r) => { img.onload = r; img.onerror = r; setTimeout(r, 2500); })));
      })()`,
    });

    const init = await cdp("Runtime.evaluate", {
      returnByValue: true,
      expression: buildInjectedController(sdkBundle, plan),
    });
    const meta = init.result?.value || {};
    const [outW, outH] = plan.outputSize;

    if (args.focusTrackPath) {
      fs.mkdirSync(path.dirname(path.resolve(args.focusTrackPath)), { recursive: true });
      fs.writeFileSync(
        args.focusTrackPath,
        JSON.stringify(
          { version: 1, dimensions: { width: outW, height: outH }, targets: meta.focusTargets || [] },
          null,
          2
        ) + "\n"
      );
    }

    if (args.screenplayPath && args.outputMp4) {
      const spDir = path.dirname(path.resolve(args.screenplayPath));
      fs.mkdirSync(spDir, { recursive: true });
      const relVideo = path.relative(spDir, path.resolve(args.outputMp4)).replace(/\\/g, "/");
      const pad = plan.backdropPadding;
      const captions = plan.acts
        .filter((a) => a.caption)
        .map((a) => ({
          start_ms: a.actStartMs + 200,
          end_ms: Math.max(a.actStartMs + 1000, a.actEndMs - 200),
          text: a.caption,
        }));
      const sp = {
        version: 1,
        recording: { path: relVideo },
        edit: {
          clips: [{ start_ms: 0, end_ms: plan.totalDurationMs }],
          cover: { at_ms: Math.min(plan.totalDurationMs - 200, Math.round(plan.acts[0].actEndMs - 500)) },
          backdrop: {
            source: { kind: "desktop", preset: plan.backdropPreset },
            padding: pad,
            radius: 16,
            shadow: 0.42,
          },
          style: {
            cursor_style: "auto",
            shortcut_style: "keycaps",
            caption_position: "auto",
            caption_theme: "auto",
            caption_scale: 0.92,
          },
          captions,
        },
        render: {
          width: outW + pad * 2,
          height: outH + pad * 2,
          fps: plan.fps,
        },
      };
      fs.writeFileSync(args.screenplayPath, JSON.stringify(sp, null, 2) + "\n");
    }

    const totalFrames = Math.round((plan.totalDurationMs / 1000) * plan.fps);
    if (!args.dryRun) {
      fs.mkdirSync(path.dirname(path.resolve(args.outputMp4)), { recursive: true });
      const ff = spawn(
        ffmpegBin,
        [
          "-y",
          "-f", "image2pipe",
          "-vcodec", "png",
          "-r", String(plan.fps),
          "-i", "-",
          "-vf", `crop=${outW}:${outH}:0:0`,
          "-c:v", "libx264",
          "-preset", "fast",
          "-crf", "11",
          "-pix_fmt", "yuv420p",
          "-colorspace", "bt709",
          "-color_primaries", "bt709",
          "-color_trc", "bt709",
          "-movflags", "+faststart",
          args.outputMp4,
        ],
        { stdio: ["pipe", "ignore", "pipe"] }
      );
      let ffErr = "";
      ff.stderr.on("data", (d) => { ffErr += d.toString(); });
      let ffExited = false;
      let ffExitErr = null;
      const ffDone = new Promise((resolve, reject) => {
        const fail = (err) => {
          ffExited = true;
          if (!ffExitErr) ffExitErr = err;
          reject(err);
        };
        ff.once("error", (err) => fail(new Error(`ffmpeg spawn error: ${err.message}`)));
        ff.stdin.on("error", (err) => fail(new Error(`ffmpeg stdin error (${err.code || err.message}): ${ffErr}`)));
        ff.once("close", (code, signal) => {
          ffExited = true;
          if (code === 0) resolve(0);
          else fail(new Error(`ffmpeg exited ${code ?? signal}: ${ffErr}`));
        });
      });
      // Prevent unhandled rejection before await if ffmpeg exits during frame capture.
      ffDone.catch(() => {});

      const reviewFrames = new Map();
      if (args.reviewDir) {
        fs.mkdirSync(args.reviewDir, { recursive: true });
        for (const a of plan.acts) {
          const sampleFrame = Math.min(totalFrames - 1, Math.round(((a.actEndMs - 600) / 1000) * plan.fps));
          reviewFrames.set(sampleFrame, path.join(args.reviewDir, `act-${a.index + 1}.png`));
        }
      }

      for (let f = 0; f < totalFrames; f++) {
        if (ffExitErr) throw ffExitErr;
        if (ffExited) throw new Error(`ffmpeg exited early before frame ${f}: ${ffErr}`);
        const tSec = f / plan.fps;
        await cdp("Runtime.evaluate", { expression: `window.__gkStepTo(${tSec.toFixed(4)})` });
        const shot = await cdp("Page.captureScreenshot", { format: "png" });
        const buf = Buffer.from(shot.data, "base64");
        if (reviewFrames.has(f)) fs.writeFileSync(reviewFrames.get(f), buf);
        if (!ff.stdin.write(buf)) {
          await Promise.race([
            new Promise((resolve) => ff.stdin.once("drain", resolve)),
            ffDone.then(() => { throw new Error(`ffmpeg exited while draining frame ${f}: ${ffErr}`); }),
          ]);
        }
      }
      ff.stdin.end();
      await ffDone;
    }

    const report = {
      ok: true,
      url: plan.url,
      title: meta.title,
      dimensions: plan.outputSize,
      stagecut_render_dimensions: [outW + plan.backdropPadding * 2, outH + plan.backdropPadding * 2],
      fps: plan.fps,
      frames: totalFrames,
      duration_ms: plan.totalDurationMs,
      acts: plan.acts.length,
      focus_targets: (meta.focusTargets || []).length,
      output: args.outputMp4,
      focus_track: args.focusTrackPath,
      screenplay: args.screenplayPath,
    };
    if (args.json) console.log(JSON.stringify(report));
    else console.log(`Recorded ${report.frames} frames (${report.dimensions.join("x")} @ ${report.fps}fps) -> ${report.output}`);
  } finally {
    try { ws?.close(); } catch {}
    try { child.kill("SIGTERM"); } catch {}
    setTimeout(() => { try { fs.rmSync(profileDir, { recursive: true, force: true }); } catch {} }, 400);
  }
}

main().catch((err) => {
  console.error("web_annotate error:", err?.message || err);
  process.exit(1);
});

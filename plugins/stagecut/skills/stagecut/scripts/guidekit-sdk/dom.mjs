/**
 * Real Web DOM Element & Text-Range Target Recognition for GuideKit.
 *
 * Replaces guessed pixel coordinates with exact live browser geometry:
 * - `resolveDomTargets()` reads `getBoundingClientRect()` for semantic panels,
 *   cards, buttons, toolbars, inputs, and canvas regions.
 * - `resolveTextRangeRects()` uses `Range.getClientRects()` to locate exact
 *   per-line baselines for arbitrary phrases inside real HTML paragraphs so
 *   hand-drawn underlines hug the exact words without overshooting.
 * - `layoutMarginNotes()` aligns borderless reading margin notes (`⑩ ⑪ ⑫`)
 *   to their source paragraphs with guaranteed zero overlap and viewport clamping.
 */

/**
 * Expand a rectangle symmetrically by `padding` (number or `{top,right,bottom,left}`)
 * and optionally clamp inside `clampBounds`.
 */
export function expandBounds(rect, padding = 0, clampBounds = null) {
  const pad =
    typeof padding === "number"
      ? { top: padding, right: padding, bottom: padding, left: padding }
      : {
          top: padding?.top ?? 0,
          right: padding?.right ?? 0,
          bottom: padding?.bottom ?? 0,
          left: padding?.left ?? 0,
        };
  let x0 = rect.x - pad.left;
  let y0 = rect.y - pad.top;
  let x1 = rect.x + rect.width + pad.right;
  let y1 = rect.y + rect.height + pad.bottom;

  if (clampBounds) {
    x0 = Math.max(clampBounds.x, x0);
    y0 = Math.max(clampBounds.y, y0);
    x1 = Math.min(clampBounds.x + clampBounds.width, x1);
    y1 = Math.min(clampBounds.y + clampBounds.height, y1);
  }
  return {
    x: Math.round(x0 * 10) / 10,
    y: Math.round(y0 * 10) / 10,
    width: Math.max(1, Math.round((x1 - x0) * 10) / 10),
    height: Math.max(1, Math.round((y1 - y0) * 10) / 10),
  };
}

/**
 * Merge fragmented `Range.getClientRects()` fragments that lie on the same visual line.
 */
export function mergeLineRects(rawRects, lineTolerance = 6) {
  const valid = [];
  for (const r of rawRects || []) {
    const w = r.width ?? (r.right - r.left);
    const h = r.height ?? (r.bottom - r.top);
    if (!Number.isFinite(w) || !Number.isFinite(h) || w < 1 || h < 1) continue;
    valid.push({
      x: r.left ?? r.x ?? 0,
      y: r.top ?? r.y ?? 0,
      width: w,
      height: h,
    });
  }
  valid.sort((a, b) => (Math.abs(a.y - b.y) <= lineTolerance ? a.x - b.x : a.y - b.y));

  const lines = [];
  for (const r of valid) {
    const last = lines[lines.length - 1];
    if (last && Math.abs(r.y - last.y) <= lineTolerance && Math.abs(r.height - last.height) <= lineTolerance * 2) {
      const minX = Math.min(last.x, r.x);
      const minY = Math.min(last.y, r.y);
      const maxX = Math.max(last.x + last.width, r.x + r.width);
      const maxY = Math.max(last.y + last.height, r.y + r.height);
      last.x = minX;
      last.y = minY;
      last.width = maxX - minX;
      last.height = maxY - minY;
    } else {
      lines.push({ ...r });
    }
  }
  return lines.map((r) => ({
    x: Math.round(r.x * 10) / 10,
    y: Math.round(r.y * 10) / 10,
    width: Math.round(r.width * 10) / 10,
    height: Math.round(r.height * 10) / 10,
  }));
}

/**
 * Resolve exact per-line client rectangles for a `substring` inside a live DOM `element`.
 * Works across inline child elements (`<strong>`, `<span>`, `<a>`, etc.).
 */
export function resolveTextRangeRects(
  element,
  substring,
  { containerRect = null, lineTolerance = 6 } = {}
) {
  if (!element || !substring || typeof document === "undefined") return [];
  const doc = element.ownerDocument || document;
  const walker = doc.createTreeWalker(element, 4 /* NodeFilter.SHOW_TEXT */);
  const segments = [];
  let fullText = "";
  let node;
  while ((node = walker.nextNode())) {
    const text = node.nodeValue || "";
    if (!text.length) continue;
    segments.push({ node, start: fullText.length, end: fullText.length + text.length });
    fullText += text;
  }

  const idx = fullText.indexOf(substring);
  if (idx < 0) return [];
  const endIdx = idx + substring.length;

  let startSeg = null;
  let endSeg = null;
  for (const seg of segments) {
    if (!startSeg && idx >= seg.start && idx < seg.end) {
      startSeg = { node: seg.node, offset: idx - seg.start };
    }
    if (endIdx > seg.start && endIdx <= seg.end) {
      endSeg = { node: seg.node, offset: endIdx - seg.start };
      break;
    }
  }
  if (!startSeg || !endSeg) return [];

  const range = doc.createRange();
  range.setStart(startSeg.node, startSeg.offset);
  range.setEnd(endSeg.node, endSeg.offset);
  const ox = containerRect ? containerRect.left ?? containerRect.x ?? 0 : 0;
  const oy = containerRect ? containerRect.top ?? containerRect.y ?? 0 : 0;
  const raw = Array.from(range.getClientRects()).map((r) => ({
    x: r.left - ox,
    y: r.top - oy,
    width: r.width,
    height: r.height,
  }));
  return mergeLineRects(raw, lineTolerance);
}

/**
 * Compute an exact, element-hugging contour polygon (for `marquee` lasso)
 * strictly OUTSIDE the recognized DOM element's bounds — guaranteed never to
 * slice across internal icons, buttons, or text.
 */
export function resolveLassoPolygonForElement(rect, { padding = 8, chamfer = 12, samplesPerEdge = 4 } = {}) {
  const b = expandBounds(rect, padding);
  const x0 = b.x;
  const y0 = b.y;
  const x1 = b.x + b.width;
  const y1 = b.y + b.height;
  const c = Math.max(0, Math.min(chamfer, b.width * 0.12, b.height * 0.12));

  const corners = [
    { x: x0 + c, y: y0 },
    { x: x1 - c, y: y0 },
    { x: x1, y: y0 + c },
    { x: x1, y: y1 - c },
    { x: x1 - c, y: y1 },
    { x: x0 + c, y: y1 },
    { x: x0, y: y1 - c },
    { x: x0, y: y0 + c },
  ];
  const pts = [];
  for (let i = 0; i < corners.length; i++) {
    const a = corners[i];
    const d = corners[(i + 1) % corners.length];
    const segLen = Math.hypot(d.x - a.x, d.y - a.y);
    const steps = segLen > c * 2.2 ? Math.max(1, samplesPerEdge) : 1;
    for (let s = 0; s < steps; s++) {
      const t = s / steps;
      pts.push({
        x: Math.round((a.x + (d.x - a.x) * t) * 10) / 10,
        y: Math.round((a.y + (d.y - a.y) * t) * 10) / 10,
      });
    }
  }
  return pts;
}

/**
 * Scan real DOM elements and produce exact `targets` bounds map plus metadata.
 *
 * `descriptors` may be:
 * - `null` / omitted: auto-discovers every `[data-gk-target]` element inside `root`
 * - `Record<string, string | Element | { selector?: string, element?: Element, text?: string, padding?: number }>`
 */
export function resolveDomTargets(
  root,
  descriptors = null,
  { padding = 0, containerElement = null, clampToViewport = true } = {}
) {
  const targets = {};
  const details = {};
  if (!root || typeof root.querySelector !== "function") {
    return { targets, details };
  }

  const containerRect = containerElement
    ? containerElement.getBoundingClientRect()
    : { left: 0, top: 0, width: typeof window !== "undefined" ? window.innerWidth : 1920, height: typeof window !== "undefined" ? window.innerHeight : 1080 };
  const clampBounds = clampToViewport
    ? { x: 0, y: 0, width: containerRect.width, height: containerRect.height }
    : null;

  const entries = [];
  if (!descriptors) {
    for (const el of root.querySelectorAll("[data-gk-target]")) {
      const id = el.getAttribute("data-gk-target");
      if (id) entries.push([id, { element: el }]);
    }
  } else {
    for (const [id, spec] of Object.entries(descriptors)) {
      if (typeof spec === "string") {
        entries.push([id, { selector: spec }]);
      } else if (spec && typeof spec.getBoundingClientRect === "function") {
        entries.push([id, { element: spec }]);
      } else if (spec && typeof spec === "object") {
        entries.push([id, spec]);
      }
    }
  }

  for (const [id, spec] of entries) {
    const el = spec.element || (spec.selector ? root.querySelector(spec.selector) : null);
    if (!el || typeof el.getBoundingClientRect !== "function") continue;
    const itemPad = spec.padding ?? padding;

    if (spec.text) {
      const lineRects = resolveTextRangeRects(el, spec.text, { containerRect });
      if (lineRects.length > 0) {
        const minX = Math.min(...lineRects.map((r) => r.x));
        const minY = Math.min(...lineRects.map((r) => r.y));
        const maxX = Math.max(...lineRects.map((r) => r.x + r.width));
        const maxY = Math.max(...lineRects.map((r) => r.y + r.height));
        const bounds = expandBounds(
          { x: minX, y: minY, width: maxX - minX, height: maxY - minY },
          itemPad,
          clampBounds
        );
        targets[id] = bounds;
        details[id] = {
          bounds,
          lineRects,
          tag: el.tagName?.toLowerCase() || "span",
          text: spec.text,
          kind: "text_range",
        };
        continue;
      }
    }

    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) continue;
    const rel = {
      x: r.left - (containerRect.left ?? 0),
      y: r.top - (containerRect.top ?? 0),
      width: r.width,
      height: r.height,
    };
    const bounds = expandBounds(rel, itemPad, clampBounds);
    targets[id] = bounds;
    details[id] = {
      bounds,
      tag: el.tagName?.toLowerCase() || "div",
      role: el.getAttribute?.("role") || null,
      label: el.getAttribute?.("aria-label") || el.getAttribute?.("data-gk-label") || null,
      kind: "element",
    };
  }

  return { targets, details };
}

/**
 * Compute collision-free vertical positions for right/left webpage reading margin notes
 * (`⑩ ⑪ ⑫`) anchored to real DOM paragraphs, ensuring zero overlap and clean viewport fit.
 */
export function layoutMarginNotes(
  items,
  { marginX, marginWidth = 310, viewportHeight = 1080, topPadding = 16, bottomPadding = 16, minGap = 18 } = {}
) {
  const sorted = [...(items || [])].sort((a, b) => a.desiredY - b.desiredY);
  const placed = [];
  let cursorY = topPadding;

  for (const item of sorted) {
    const h = item.height ?? 64;
    const y = Math.max(item.desiredY, cursorY);
    placed.push({
      ...item,
      x: Math.round(marginX),
      y: Math.round(y),
      width: Math.round(marginWidth),
      height: Math.round(h),
    });
    cursorY = y + h + minGap;
  }

  // Pull up softly if bottom note overflows viewport
  if (placed.length > 0) {
    const last = placed[placed.length - 1];
    const maxBottom = viewportHeight - bottomPadding;
    if (last.y + last.height > maxBottom) {
      let overflow = last.y + last.height - maxBottom;
      for (let i = placed.length - 1; i >= 0 && overflow > 0; i--) {
        const minTop = i === 0 ? topPadding : placed[i - 1].y + placed[i - 1].height + minGap;
        const canShift = Math.max(0, placed[i].y - minTop);
        const shift = Math.min(overflow, canShift);
        placed[i].y = Math.round(placed[i].y - shift);
        overflow -= shift;
      }
    }
  }
  return placed;
}

/**
 * Continuously keep GuideKit targets synchronized with live DOM layout changes
 * (scroll, window resize, CSS transitions, and dynamic panel toggles).
 */
export function observeDomTargets(root, descriptors, onUpdate, opts = {}) {
  let rafId = 0;
  let stopped = false;

  const schedule = () => {
    if (stopped || rafId) return;
    const raf = typeof requestAnimationFrame === "function" ? requestAnimationFrame : (fn) => setTimeout(fn, 16);
    rafId = raf(() => {
      rafId = 0;
      if (stopped) return;
      onUpdate(resolveDomTargets(root, descriptors, opts));
    });
  };

  schedule();

  const onScrollOrResize = () => schedule();
  if (typeof window !== "undefined") {
    window.addEventListener("scroll", onScrollOrResize, { passive: true, capture: true });
    window.addEventListener("resize", onScrollOrResize, { passive: true });
  }
  let ro = null;
  if (typeof ResizeObserver === "function" && root instanceof Element) {
    ro = new ResizeObserver(schedule);
    ro.observe(root);
  }
  let mo = null;
  if (typeof MutationObserver === "function" && root instanceof Node) {
    mo = new MutationObserver(schedule);
    mo.observe(root, { attributes: true, childList: true, subtree: true });
  }

  return () => {
    stopped = true;
    if (rafId && typeof cancelAnimationFrame === "function") cancelAnimationFrame(rafId);
    if (typeof window !== "undefined") {
      window.removeEventListener("scroll", onScrollOrResize, { capture: true });
      window.removeEventListener("resize", onScrollOrResize);
    }
    ro?.disconnect();
    mo?.disconnect();
  };
}

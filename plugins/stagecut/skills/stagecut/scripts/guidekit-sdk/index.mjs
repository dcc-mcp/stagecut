/**
 * @guidekit/sdk — Zero-dependency JS/TS protocol builders, geometry helpers,
 * and Skydive physics utilities for WebView / AuroraView / Electron / Browser hosts.
 */

export const AGENT_MARK_PROTOCOL = "guidekit.agent-mark.v1";
export const TOOL_CALL_PROTOCOL = "guidekit.tool-call.v1";

export const ALL_MARQUEE_HANDLES = [
  "top_left",
  "top",
  "top_right",
  "right",
  "bottom_right",
  "bottom",
  "bottom_left",
  "left",
];

/** Critically damped ease (omega = 7). */
export function criticallyDampedEase(t, omega = 7.0) {
  const u = Math.max(0, Math.min(1, t));
  if (u <= 0) return 0;
  if (u >= 1) return 1;
  const f = (x) => 1 - (1 + omega * x) * Math.exp(-omega * x);
  return f(u) / f(1);
}

/** 8 resize handle rectangles matching `guidekit::ink::selection_handle_rects`. */
export function selectionHandleRects(bounds, scale = 1.0) {
  const s = 8 * scale;
  const h = s * 0.5;
  const x0 = bounds.x;
  const y0 = bounds.y;
  const xm = bounds.x + bounds.width * 0.5;
  const ym = bounds.y + bounds.height * 0.5;
  const x1 = bounds.x + bounds.width;
  const y1 = bounds.y + bounds.height;
  const coords = [
    ["top_left", x0, y0],
    ["top", xm, y0],
    ["top_right", x1, y0],
    ["right", x1, ym],
    ["bottom_right", x1, y1],
    ["bottom", xm, y1],
    ["bottom_left", x0, y1],
    ["left", x0, ym],
  ];
  return coords.map(([handle, cx, cy]) => ({
    handle,
    x: cx - h,
    y: cy - h,
    width: s,
    height: s,
  }));
}

/** Adaptive 8-point + edge hit-testing for rectangular selections. */
export function hitTestSelectionHandle(point, bounds, scale = 1.0) {
  const pad = 2 * scale;
  for (const r of selectionHandleRects(bounds, scale)) {
    if (
      point.x >= r.x - pad &&
      point.x <= r.x + r.width + pad &&
      point.y >= r.y - pad &&
      point.y <= r.y + r.height + pad
    ) {
      return r.handle;
    }
  }
  const edgeMargin = Math.max(2 * scale, Math.min(Math.min(bounds.width, bounds.height) / 6, 4 * scale));
  const nearTop = Math.abs(point.y - bounds.y) <= edgeMargin;
  const nearBottom = Math.abs(point.y - (bounds.y + bounds.height)) <= edgeMargin;
  const nearLeft = Math.abs(point.x - bounds.x) <= edgeMargin;
  const nearRight = Math.abs(point.x - (bounds.x + bounds.width)) <= edgeMargin;
  const inX = point.x >= bounds.x - edgeMargin && point.x <= bounds.x + bounds.width + edgeMargin;
  const inY = point.y >= bounds.y - edgeMargin && point.y <= bounds.y + bounds.height + edgeMargin;
  if (nearTop && inX) return "top";
  if (nearBottom && inX) return "bottom";
  if (nearLeft && inY) return "left";
  if (nearRight && inY) return "right";
  return null;
}

export const Marks = {
  circle(id, targetId, opts = {}) {
    return { kind: "circle", id, anchor: { target_id: targetId }, ...opts };
  },
  arrow(id, fromTarget, toTarget, opts = {}) {
    return { kind: "arrow", id, from: { target_id: fromTarget }, to: { target_id: toTarget }, ...opts };
  },
  underline(id, targetId, opts = {}) {
    return { kind: "underline", id, anchor: { target_id: targetId }, ...opts };
  },
  note(id, targetId, body, opts = {}) {
    return { kind: "note", id, anchor: { target_id: targetId }, body, ...opts };
  },
  feltPen(id, points, opts = {}) {
    return {
      kind: "brush",
      id,
      points,
      width: 7,
      color: "accent",
      width_model: "physical_nib",
      nib: "felt_pen",
      ...opts,
    };
  },
  chiselHighlighter(id, points, opts = {}) {
    return {
      kind: "brush",
      id,
      points,
      width: 22,
      color: "yellow",
      opacity: 0.44,
      width_model: "physical_nib",
      nib: "chisel_highlighter",
      ...opts,
    };
  },
  marqueeRect(id, bounds, opts = {}) {
    return {
      kind: "marquee",
      id,
      bounds,
      marching_ants: true,
      handles: true,
      drag_sweep: true,
      size_badge: true,
      ...opts,
    };
  },
  marqueeLasso(id, points, opts = {}) {
    return {
      kind: "marquee",
      id,
      points,
      marching_ants: true,
      handles: false,
      drag_sweep: false,
      size_badge: true,
      ...opts,
    };
  },
  platter(id, body, opts = {}) {
    return { kind: "platter", id, body, ...opts };
  },
  pointer(id, opts = {}) {
    return { kind: "pointer", id, treatment: "skydive", trail: true, smear: true, ...opts };
  },
  ripple(id, opts = {}) {
    return { kind: "ripple", id, ...opts };
  },
  spotlight(id, targetId, opts = {}) {
    return { kind: "spotlight", id, anchor: { target_id: targetId }, ...opts };
  },
  rect(id, opts = {}) {
    return { kind: "rect", id, ...opts };
  },
  line(id, from, to, opts = {}) {
    return { kind: "line", id, from, to, ...opts };
  },
  arc(id, opts = {}) {
    return { kind: "arc", id, ...opts };
  },
  text(id, position, text, opts = {}) {
    return { kind: "text", id, position, text, ...opts };
  },
  eraser(id, points, opts = {}) {
    return { kind: "brush", id, points, width: 20, width_model: "physical_nib", nib: "eraser", ...opts };
  },
  whiteboard(id, bounds, opts = {}) {
    return { kind: "whiteboard", id, bounds, paper: "dot_grid", pull_out: true, ...opts };
  },
  reply(id, lines, opts = {}) {
    return { kind: "reply", id, lines, interval_ms: 180, ...opts };
  },
  callout(id, step, opts = {}) {
    return { kind: "callout", id, step, style: "hand", ...opts };
  },
  box3d(id, bounds, opts = {}) {
    return { kind: "box3d", id, bounds, color: "cyan", show_axes: true, ...opts };
  },
  statusPill(id, title, opts = {}) {
    return { kind: "status_pill", id, title, variant: "working", dismissible: true, ...opts };
  },
  marginNote(id, targetId, body, opts = {}) {
    return {
      kind: "note",
      id,
      anchor: { target_id: targetId, nx: 1.0, ny: 0.5 },
      body,
      appearance: "margin",
      placement: "right",
      ...opts,
    };
  },
};

export class GuideKitSession {
  constructor({ guideId, stepId = "step_1", surface, capture = "exclude" }) {
    this.guideId = guideId;
    this.stepId = stepId;
    this.surface = surface;
    this.capture = capture;
    this.generation = 0;
    this.targets = {};
    this.currentMarks = [];
  }

  setTarget(id, bounds) {
    this.targets[id] = bounds;
    return this;
  }

  buildShow(marks, { coordinateSpace = "surface", picture = null } = {}) {
    const nextGen = this.generation + 1;
    const req = {
      protocol: AGENT_MARK_PROTOCOL,
      operation: "show",
      guide_id: this.guideId,
      step_id: this.stepId,
      surface: this.surface,
      coordinate_space: coordinateSpace,
      targets: this.targets,
      marks,
      generation: nextGen,
    };
    if (this.generation > 0) req.current_generation = this.generation;
    if (this.capture) req.capture = this.capture;
    if (picture) req.picture = picture;
    this.generation = nextGen;
    this.currentMarks = [...marks];
    return req;
  }

  buildPatch({ upsert = [], remove = [] } = {}) {
    const removeSet = new Set(remove);
    const merged = this.currentMarks.filter((m) => !removeSet.has(m.id));
    for (const m of upsert) {
      const idx = merged.findIndex((e) => e.id === m.id);
      if (idx >= 0) merged[idx] = m;
      else merged.push(m);
    }
    return this.buildShow(merged);
  }

  buildClear(reason = "stop") {
    const nextGen = this.generation + 1;
    const req = {
      protocol: AGENT_MARK_PROTOCOL,
      operation: "clear",
      guide_id: this.guideId,
      step_id: this.stepId,
      surface: this.surface,
      generation: nextGen,
      reason,
    };
    if (this.generation > 0) req.current_generation = this.generation;
    this.generation = nextGen;
    this.currentMarks = [];
    return req;
  }

  /** Build a `guidekit-overlay` IPC message binding to a target process ID (follow move/resize & auto-hide). */
  buildBindPid(pid, options = {}) {
    if (!Number.isInteger(pid) || pid <= 0) {
      throw new RangeError("buildBindPid requires a positive integer pid");
    }
    return {
      op: "bind_target",
      pid,
      options: {
        follow_move: options.followMove ?? true,
        follow_resize: options.followResize ?? true,
        follow_visibility: options.followVisibility ?? true,
        follow_z_order: options.followZOrder ?? true,
        hide_when_unfocused: options.hideWhenUnfocused ?? false,
        hide_when_occluded: options.hideWhenOccluded ?? true,
        auto_clear_on_exit: options.autoClearOnExit ?? true,
      },
    };
  }

  /** Build a `guidekit-overlay` IPC message binding to a native window handle (optionally with owning PID). */
  buildBindWindow(hwnd, options = {}) {
    if (!hwnd) {
      throw new RangeError("buildBindWindow requires a non-zero hwnd");
    }
    const msg = {
      op: "bind_target",
      hwnd,
      options: {
        follow_move: options.followMove ?? true,
        follow_resize: options.followResize ?? true,
        follow_visibility: options.followVisibility ?? true,
        follow_z_order: options.followZOrder ?? true,
        hide_when_unfocused: options.hideWhenUnfocused ?? false,
        hide_when_occluded: options.hideWhenOccluded ?? true,
        auto_clear_on_exit: options.autoClearOnExit ?? true,
      },
    };
    if (options.pid) msg.pid = options.pid;
    return msg;
  }

  /** Build a `guidekit-overlay` IPC message detaching from any bound PID/window. */
  buildUnbindTarget() {
    return { op: "unbind_target" };
  }

  /** Build a `guidekit-overlay` IPC message switching to a physical monitor board (`DisplayAnnotationBoards`). */
  buildBindMonitor(monitorIndex, surfaceId = null) {
    const msg = { op: "bind_monitor", monitor_index: monitorIndex };
    if (surfaceId) msg.surface_id = surfaceId;
    return msg;
  }

  /** Build a `guidekit-overlay` IPC message dismissing a single mark by id. */
  buildDismissMark(id) {
    return { op: "dismiss_mark", id };
  }
}

export {
  renderFrameToCanvas,
  setupHiDpiCanvas,
  drawOrganicTaperStroke,
  drawCopicMarkerStroke,
  drawChiselHighlighter,
  drawEraserTip,
  resolveColor,
  circledBadge,
  GuideKitWebOverlay,
} from "./canvas.mjs";

export {
  expandBounds,
  mergeLineRects,
  resolveTextRangeRects,
  resolveLassoPolygonForElement,
  resolveDomTargets,
  layoutMarginNotes,
  observeDomTargets,
} from "./dom.mjs";

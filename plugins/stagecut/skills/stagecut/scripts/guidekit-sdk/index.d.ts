export const AGENT_MARK_PROTOCOL: "guidekit.agent-mark.v1";
export const TOOL_CALL_PROTOCOL: "guidekit.tool-call.v1";

export type MarqueeHandle =
  | "top_left"
  | "top"
  | "top_right"
  | "right"
  | "bottom_right"
  | "bottom"
  | "bottom_left"
  | "left";

export type BrushNib = "felt_pen" | "chisel_highlighter" | "marker" | "eraser" | "vector";
export type MarqueeAction = "select" | "copy" | "cut" | "paste" | "move" | "resize";

export interface WindowFollowOptions {
  followMove?: boolean;
  followResize?: boolean;
  followVisibility?: boolean;
  followZOrder?: boolean;
  hideWhenUnfocused?: boolean;
  hideWhenOccluded?: boolean;
  autoClearOnExit?: boolean;
  pid?: number;
}

export interface Point {
  x: number;
  y: number;
}

export interface Bounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface Surface {
  id: string;
  clip: Bounds;
  scale: 1 | 1.5 | 2;
  theme: "light" | "dark";
  device_pixel_ratio?: number;
  ink_style?: "clean" | "hand";
  obstacles?: Bounds[];
}

export const ALL_MARQUEE_HANDLES: readonly MarqueeHandle[];

export function criticallyDampedEase(t: number, omega?: number): number;
export function selectionHandleRects(
  bounds: Bounds,
  scale?: number
): Array<Bounds & { handle: MarqueeHandle }>;
export function hitTestSelectionHandle(
  point: Point,
  bounds: Bounds,
  scale?: number
): MarqueeHandle | null;

export const Marks: Record<string, (...args: any[]) => Record<string, any>>;

export class GuideKitSession {
  guideId: string;
  stepId: string;
  surface: Surface;
  capture: "exclude" | "include" | null;
  generation: number;
  targets: Record<string, Bounds>;
  currentMarks: Array<Record<string, any>>;

  constructor(opts: {
    guideId: string;
    stepId?: string;
    surface: Surface;
    capture?: "exclude" | "include" | null;
  });
  setTarget(id: string, bounds: Bounds): this;
  buildShow(
    marks: Array<Record<string, any>>,
    opts?: { coordinateSpace?: "surface" | "normalized_1000" | "picture_px"; picture?: { width: number; height: number } | null }
  ): Record<string, any>;
  buildPatch(opts?: { upsert?: Array<Record<string, any>>; remove?: string[] }): Record<string, any>;
  buildClear(reason?: "stop" | "takeover" | "step_change"): Record<string, any>;
  buildBindPid(pid: number, options?: WindowFollowOptions): Record<string, any>;
  buildBindWindow(hwnd: number, options?: WindowFollowOptions): Record<string, any>;
  buildUnbindTarget(): { op: "unbind_target" };
  buildBindMonitor(monitorIndex: number, surfaceId?: string | null): Record<string, any>;
  buildDismissMark(id: string): { op: "dismiss_mark"; id: string };
}

export function renderFrameToCanvas(
  ctx: CanvasRenderingContext2D,
  frame: Record<string, any>,
  elapsedS?: number,
  opts?: { dpr?: number; cssWidth?: number; cssHeight?: number; domTextLayer?: boolean }
): void;

export function setupHiDpiCanvas(
  canvas: HTMLCanvasElement,
  cssWidth: number,
  cssHeight: number,
  dpr?: number
): { ctx: CanvasRenderingContext2D | null; dpr: number; cssWidth: number; cssHeight: number };

export function expandBounds(
  rect: Bounds,
  padding?: number | { top?: number; right?: number; bottom?: number; left?: number },
  clampBounds?: Bounds | null
): Bounds;

export function mergeLineRects(
  rawRects: Array<{ x?: number; y?: number; left?: number; top?: number; width?: number; height?: number; right?: number; bottom?: number }>,
  lineTolerance?: number
): Bounds[];

export function resolveTextRangeRects(
  element: Element,
  substring: string,
  opts?: { containerRect?: { left?: number; top?: number; x?: number; y?: number } | null; lineTolerance?: number }
): Bounds[];

export function resolveLassoPolygonForElement(
  rect: Bounds,
  opts?: { padding?: number; chamfer?: number; samplesPerEdge?: number }
): Point[];

export function resolveDomTargets(
  root: ParentNode,
  descriptors?: Record<string, string | Element | { selector?: string; element?: Element; text?: string; padding?: number }> | null,
  opts?: { padding?: number; containerElement?: Element | null; clampToViewport?: boolean }
): { targets: Record<string, Bounds>; details: Record<string, any> };

export function layoutMarginNotes<T extends { desiredY: number; height?: number }>(
  items: T[],
  opts: { marginX: number; marginWidth?: number; viewportHeight?: number; topPadding?: number; bottomPadding?: number; minGap?: number }
): Array<T & Bounds>;

export function observeDomTargets(
  root: ParentNode,
  descriptors: Record<string, any> | null,
  onUpdate: (res: { targets: Record<string, Bounds>; details: Record<string, any> }) => void,
  opts?: { padding?: number; containerElement?: Element | null; clampToViewport?: boolean }
): () => void;

export class GuideKitWebOverlay {
  constructor(container?: HTMLElement, opts?: { onDismiss?: (id: string) => void });
  resize(): void;
  setScene(scene: Record<string, any>, opts?: { resetClock?: boolean }): void;
  dismissMark(id: string): void;
  clear(): void;
  destroy(): void;
}

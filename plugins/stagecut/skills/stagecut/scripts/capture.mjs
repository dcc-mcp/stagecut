#!/usr/bin/env node
// Timestamped CDP frame + pointer capture helper for StageCut (`stagecut encode-capture`).
// Requires Playwright in the calling project (`playwright` or `playwright-core`).
import fs from "node:fs";
import path from "node:path";

const bindings = new WeakMap();
const buttons = ["left", "middle", "right", "back", "forward"];

function installPointerListeners(captureModifiers) {
  if (window.__stagecutCaptureCleanup) return;
  const controller = new AbortController();
  window.__stagecutCaptureCleanup = () => {
    controller.abort();
    delete window.__stagecutCaptureCleanup;
  };
  const cancel = () => window.__stagecutPointer({type:"pointercancel", x:0, y:0});
  const emit = (event) => {
    if (event.type === "mouseup" && (event.clientX < 0 || event.clientX >= window.innerWidth ||
        event.clientY < 0 || event.clientY >= window.innerHeight)) return cancel();
    window.__stagecutPointer({
      type: event.type === "mousedown" ? "pointerdown" : event.type === "mouseup" ? "pointerup" : "pointermove",
      x: event.clientX,
      y: event.clientY,
      button: event.button,
      modifiers: captureModifiers && event.type === "mousedown"
        ? ["ctrl","alt","shift","meta"].filter(key => event[key + "Key"]) : [],
    });
  };
  // Mouse down/up also report secondary buttons while another button is held.
  for (const type of ["pointermove", "mousedown", "mouseup"]) {
    window.addEventListener(type, emit, { capture: true, passive: true, signal: controller.signal });
  }
  for (const type of ["blur", "pointercancel", "pagehide"]) {
    window.addEventListener(type, cancel, { signal: controller.signal });
  }
}

/**
 * Attach CDP screencast and pointer tracking to a Playwright Page.
 * Writes PNG frames and `manifest.json` into `outputDir`.
 */
export async function startCapture(page, outputDir, options = {}) {
  const { maxFrames = 600, everyNthFrame = 1 } = options;
  if (![maxFrames, everyNthFrame].every((n) => Number.isInteger(n) && n > 0)) {
    throw new Error("maxFrames and everyNthFrame must be positive integers");
  }
  fs.mkdirSync(outputDir, { recursive: true });
  const manifestPath = path.join(outputDir, "manifest.json");
  if (fs.existsSync(manifestPath)) throw new Error("Capture manifest already exists");
  const binding = bindings.get(page) ?? {};
  if (binding.active) throw new Error("Capture already active on this page");
  // Reserve synchronously, including the very first exposeFunction call.
  const take = {};
  binding.active = take;
  bindings.set(page, binding);
  const unlock = () => {
    if (binding.active === take) binding.active = undefined;
  };
  try {
    if (!binding.exposed) {
      await page.exposeFunction("__stagecutPointer", (ev) => binding.active?.record?.(ev));
      binding.exposed = true;
    }
    return await openCapture(page, outputDir, manifestPath, maxFrames, everyNthFrame, take, unlock, options.captureModifiers === true);
  } catch (error) {
    unlock();
    throw error;
  }
}

async function openCapture(page, outputDir, manifestPath, maxFrames, everyNthFrame, take, unlock, captureModifiers) {
  const viewport = await page.evaluate(() => ({
    width: window.innerWidth,
    height: window.innerHeight,
    dpr: window.devicePixelRatio || 1,
  }));
  const cdp = await page.context().newCDPSession(page);
  const origin = Date.now() / 1000;
  const startHr = process.hrtime.bigint();
  const now = () => origin + Number(process.hrtime.bigint() - startHr) / 1e9;

  const frames = [];
  const events = [];
  let stopped = false;
  let failure;
  let limitTime;
  const record = ({ type, x, y, button, modifiers }) => {
    if (stopped || failure || limitTime !== undefined) return;
    if (!Number.isFinite(x) || !Number.isFinite(y) ||
        x < 0 || x >= viewport.width || y < 0 || y >= viewport.height) return;
    const pressed = ["click", "pointerdown", "pointerup"].includes(type);
    if (!pressed && type !== "pointermove" && type !== "pointercancel") return;
    if (pressed && (!Number.isInteger(button) || !buttons[button])) return;
    const keys = captureModifiers && Array.isArray(modifiers)
      ? ["ctrl","alt","shift","meta"].filter(key => modifiers.includes(key)) : [];
    events.push({ epochSeconds: now(), type, x, y, ...(pressed ? { button } : {}),
      ...(keys.length ? { modifiers: keys } : {}) });
  };
  take.record = record;

  // Reserve order before sending the ACK. ACKs may complete out of order
  // or after stop() has returned.
  const onFrame = (event) => {
    const epochSeconds = now();
    cdp.send("Page.screencastFrameAck", { sessionId: event.sessionId }).catch(() => {});
    if (stopped || failure) return;
    if (frames.length >= maxFrames) {
      limitTime ??= epochSeconds;
      return;
    }
    const file = `frame-${String(frames.length + 1).padStart(5, "0")}.png`;
    try {
      fs.writeFileSync(path.join(outputDir, file), Buffer.from(event.data, "base64"), { flag: "wx" });
      frames.push({ epochSeconds, file, metadata: event.metadata });
    } catch (error) {
      failure = error;
    }
  };
  const onNavigation = () => {
    if (!stopped) page.evaluate(installPointerListeners, captureModifiers).catch(() => {});
  };
  const release = async () => {
    stopped = true;
    page.off("domcontentloaded", onNavigation);
    cdp.off("Page.screencastFrame", onFrame);
    await page.evaluate(() => window.__stagecutCaptureCleanup?.()).catch(() => {});
    await cdp.detach().catch(() => {});
    unlock();
  };
  cdp.on("Page.screencastFrame", onFrame);
  page.on("domcontentloaded", onNavigation);
  try {
    await page.evaluate(installPointerListeners, captureModifiers);
    await cdp.send("Page.startScreencast", { format: "png", everyNthFrame });
  } catch (error) {
    await release();
    throw error;
  }

  return {
    recordMarker(kind, x, y, button = "left") {
      record({ type: kind === "move" ? "pointermove" : kind, x, y,
        button: typeof button === "string" ? buttons.indexOf(button) : button });
    },
    async stop() {
      if (stopped) throw new Error("Capture already stopped");
      stopped = true;
      const stopTime = limitTime ?? now();
      await cdp.send("Page.stopScreencast").catch(() => {});
      await release();
      if (failure) throw failure;
      if (!frames.length) throw new Error("Capture ended before its first frame");
      const manifest = {
        version: 1,
        source: "cdp",
        viewport,
        stopEpochSeconds: Math.max(stopTime, frames.at(-1).epochSeconds + 0.000001),
        frames,
        events,
      };
      fs.writeFileSync(manifestPath, JSON.stringify(manifest, null, 2) + "\n", { flag: "wx" });
      return { manifestPath, frameCount: frames.length, pointerCount: events.length, truncated: limitTime !== undefined };
    },
  };
}

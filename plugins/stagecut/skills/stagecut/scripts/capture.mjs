#!/usr/bin/env node
// Timestamped CDP frame + pointer capture helper for StageCut (`stagecut encode-capture`).
// Requires Playwright in the calling project (`playwright` or `playwright-core`).
import fs from "node:fs";
import path from "node:path";

/**
 * Attach CDP screencast and pointer tracking to a Playwright Page.
 * Writes PNG frames and `manifest.json` into `outputDir`.
 */
export async function startCapture(page, outputDir, options = {}) {
  const { maxFrames = 600, everyNthFrame = 1 } = options;
  fs.mkdirSync(outputDir, { recursive: true });

  const cdp = await page.context().newCDPSession(page);
  const startHr = process.hrtime.bigint();
  const elapsedMs = () => Number((process.hrtime.bigint() - startHr) / 1_000_000n);

  const frames = [];
  const pointer = [];
  let frameIndex = 0;

  await page.exposeFunction("__stagecutPointer", (ev) => {
    pointer.push({
      timeMs: elapsedMs(),
      x: Number(ev.x) || 0,
      y: Number(ev.y) || 0,
      kind: ev.kind === "click" ? "click" : "move",
      ...(ev.kind === "click" ? { button: ev.button || "left" } : {}),
    });
  });

  await page.evaluate(() => {
    if (window.__stagecutCaptureInstalled) return;
    window.__stagecutCaptureInstalled = true;
    const emit = (kind, e) => {
      if (typeof window.__stagecutPointer === "function") {
        window.__stagecutPointer({
          kind,
          x: e.clientX,
          y: e.clientY,
          button: e.button === 2 ? "right" : e.button === 1 ? "middle" : "left",
        });
      }
    };
    window.addEventListener("pointermove", (e) => emit("move", e), { capture: true, passive: true });
    window.addEventListener("pointerdown", (e) => emit("click", e), { capture: true, passive: true });
  });

  cdp.on("Page.screencastFrame", async (event) => {
    const timeMs = elapsedMs();
    try {
      await cdp.send("Page.screencastFrameAck", { sessionId: event.sessionId });
    } catch {
      // Ignore ack errors if the page is closing.
    }
    if (frameIndex >= maxFrames) return;
    frameIndex += 1;
    const file = `frame-${String(frameIndex).padStart(5, "0")}.png`;
    fs.writeFileSync(path.join(outputDir, file), Buffer.from(event.data, "base64"));
    frames.push({ timeMs, file });
  });

  await cdp.send("Page.startScreencast", {
    format: "png",
    everyNthFrame,
  });

  return {
    recordMarker(kind, x, y, button = "left") {
      pointer.push({ timeMs: elapsedMs(), x, y, kind, ...(kind === "click" ? { button } : {}) });
    },
    async stop() {
      try {
        await cdp.send("Page.stopScreencast");
      } catch {
        // Ignore stop errors if the page already closed.
      }
      const metrics = await page.evaluate(() => ({
        width: window.innerWidth,
        height: window.innerHeight,
        deviceScaleFactor: window.devicePixelRatio || 1,
      }));
      const manifest = {
        version: 1,
        viewport: metrics,
        frames,
        pointer,
      };
      const manifestPath = path.join(outputDir, "manifest.json");
      fs.writeFileSync(manifestPath, JSON.stringify(manifest, null, 2) + "\n", "utf8");
      return { manifestPath, frameCount: frames.length, pointerCount: pointer.length };
    },
  };
}

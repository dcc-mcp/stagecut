import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { startCapture } from "../plugins/stagecut/skills/stagecut/scripts/capture.mjs";

// Transport-only fixture. Keep ACKs pending so stop cannot rely on their order.
function fixture(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "stagecut-capture-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const page = Object.assign(new EventEmitter(), {
    context: () => ({
      newCDPSession: async () => {
        const session = new EventEmitter();
        session.send = async (name) => {
          if (name === "Page.screencastFrameAck") return new Promise(() => {});
        };
        session.detach = async () => { session.detached = true; };
        page.session = session;
        return session;
      },
    }),
    async exposeFunction(name, callback) {
      assert.equal(this[name], undefined);
      this[name] = callback;
    },
    async evaluate() { return { width: 80, height: 45, dpr: 2 }; },
    frame(n) {
      const data = Buffer.from([n]).toString("base64");
      this.session.emit("Page.screencastFrame", { data, sessionId: n });
    },
  });
  return { root, page };
}

test("frame order, pointer mapping and a second capture on the same page", async (t) => {
  const { root, page } = fixture(t);
  const take = await startCapture(page, root);
  page.frame(1);
  take.recordMarker("move", 30, 20);
  page.__stagecutPointer({ type: "click", x: 10, y: 12, button: 2 });
  page.frame(2);
  const { manifestPath } = await take.stop();
  const m = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
  assert.deepEqual(m.events.map(e => e.type), ["pointermove", "click"]);
  assert.equal(m.events[1].button, 2);
  assert.equal(m.frames.length, 2);
  assert.ok(m.frames[0].epochSeconds <= m.events[0].epochSeconds);
  assert.ok(m.events[1].epochSeconds <= m.frames[1].epochSeconds);
  assert.ok(m.stopEpochSeconds > m.frames[1].epochSeconds);
  assert.ok(page.session.detached);
  assert.equal(page.listenerCount("domcontentloaded"), 0);
  await assert.rejects(startCapture(page, root), /already exists/);
  const again = await startCapture(page, path.join(root, "again"), { maxFrames: 1 });
  page.frame(3);
  page.frame(4);
  again.recordMarker("click", 1, 1);
  const result = await again.stop();
  assert.equal(result.truncated, true);
  assert.equal(result.pointerCount, 0);
  assert.equal(result.frameCount, 1);
});

test("only one caller can acquire a page, including during setup and after reuse", async (t) => {
  const { root, page } = fixture(t);
  for (const pass of ["first", "again"]) {
    const first = startCapture(page, path.join(root, pass));
    await assert.rejects(startCapture(page, path.join(root, pass + "-race")), /already active/);
    const handle = await first;
    page.frame(1);
    page.__stagecutPointer({type: "click", x: 12, y: 21, button: 0});
    assert.equal((await handle.stop()).pointerCount, 1);
  }
});

test("button transitions keep the source clock and modifiers are opt-in", async (t) => {
  const { root, page } = fixture(t);
  for (const captureModifiers of [false, true]) {
    const take = await startCapture(page, path.join(root, String(captureModifiers)), { captureModifiers });
    page.frame(1);
    page.__stagecutPointer({ type:"pointerdown", x:10, y:10, button:1, modifiers:["alt", "untrusted"] });
    page.__stagecutPointer({ type:"pointermove", x:40, y:12, button:-1 });
    page.__stagecutPointer({ type:"pointerup", x:40, y:12, button:1 });
    page.__stagecutPointer({ type:"pointercancel", x:0, y:0 });
    const { manifestPath } = await take.stop();
    const { events } = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
    assert.deepEqual(events.map(e => e.type), ["pointerdown","pointermove","pointerup","pointercancel"]);
    assert.equal(events[0].button,1);
    assert.deepEqual(events[0].modifiers,captureModifiers ? ["alt"] : undefined);
    assert.ok(events[0].epochSeconds <= events[2].epochSeconds);
  }
});

test("failed setup releases the page without exposing the binding twice", async (t) => {
  const { root, page } = fixture(t);
  const evaluate = page.evaluate;
  page.evaluate = async () => { throw new Error("Navigation interrupted"); };
  await assert.rejects(startCapture(page, root), /Navigation interrupted/);
  page.evaluate = evaluate;
  const take = await startCapture(page, root);
  page.frame(1);
  assert.equal((await take.stop()).frameCount, 1);
});

test("empty or conflicting captures cannot publish a broken manifest", async (t) => {
  const { root, page } = fixture(t);
  const take = await startCapture(page, root);
  await assert.rejects(take.stop(), /first frame/);
  const existing = path.join(root, "frame-00001.png");
  fs.writeFileSync(existing, "original");
  const next = await startCapture(page, root);
  page.frame(1);
  await assert.rejects(next.stop(), /EEXIST/);
  assert.equal(fs.readFileSync(existing, "utf8"), "original");
  assert.ok(!fs.existsSync(path.join(root, "manifest.json")));
});

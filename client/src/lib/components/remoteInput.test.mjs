import assert from "node:assert/strict";
import test from "node:test";
import { imagePoint, previewKey } from "./remoteInput.ts";

const screen = { left: 10, top: 40, width: 800, height: 600 };

test("preview coordinates exclude the top and bottom letterbox", () => {
  const point = (x, y) => imagePoint(screen, 1600, 900, x, y);
  assert.deepEqual(point(410, 340), { x: 0.5, y: 0.5 });
  assert.deepEqual(point(10, 115), { x: 0, y: 0 });
  assert.equal(point(410, 114), null);
  assert.equal(point(410, 565), null);
  assert.equal(point(810, 340), null);
});

test("portrait preview excludes side bars and maps fractional CSS pixels", () => {
  const rect = { left: 10.5, top: 22.25, width: 700, height: 500 };
  const point = (x, y) => imagePoint(rect, 900, 1500, x, y);
  assert.deepEqual(point(285.5, 397.25), { x: 0.25, y: 0.75 });
  assert.equal(point(210, 100), null);
  assert.equal(point(510.5, 100), null);
  assert.equal(imagePoint(rect, 0, 0, 150, 150), null);
  assert.equal(point(NaN, 80), null);
});

test("Escape, Tab, IME composition and application shortcuts stay local", () => {
  for (const input of [
    { key: "Escape" }, { key: "Tab" }, { key: "F5" }, { key: "Control" },
    { key: "r", ctrlKey: true }, { key: "v", metaKey: true }, { key: "a", altKey: true },
    { key: "a", repeat: true }, { key: "a", isComposing: true }, { key: "Enter", keyCode: 229 },
    { key: " ", defaultPrevented: true },
  ]) assert.equal(previewKey(input), null);
});

test("focused input sends one complete command per supported key", () => {
  assert.deepEqual(previewKey({ key: "A" }), { kind: "text", text: "A" });
  assert.deepEqual(previewKey({ key: "Enter" }), { kind: "key", keys: ["enter"] });
  assert.deepEqual(previewKey({ key: "ArrowRight", shiftKey: true }), { kind: "key", keys: ["shift", "right"] });
});

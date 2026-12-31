import { createRequire } from "node:module";
import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
import { test } from "node:test";
const require = createRequire(import.meta.url);
const { openDevice, input, key } = require("../../src-tauri/src/mobile_simulator/live.cjs");

test("the bundled native addon notice matches the pinned simulator version", () => {
  const version = require("../../package.json").dependencies["serve-sim"];
  const notice = new URL("../../src-tauri/resources/mobile-simulator/serve-sim-LICENSE", import.meta.url);
  assert.equal(readFileSync(notice, "utf8").split(" ")[1], version);
});

test("live capture and input use the selected simulator without a guest executable", () => {
  const addon = {
    SimCapture: class { constructor(device) { this.device = device; } },
    SimHID: class { constructor(device, helper) { this.device = device; this.helper = helper; } },
  };
  const { capture, hid } = openDevice(addon, "selected");
  assert.equal(capture.device, "selected");
  assert.equal(hid.device, capture.device);
  assert.equal(hid.helper, "");
});

test("all printable ASCII maps to a valid HID key", () => {
  for (let code = 32; code < 127; code++) assert.ok(Number.isInteger(key(String.fromCharCode(code))[0]));
  assert.deepEqual(key("A"), [4, true]);
  assert.deepEqual(key("a"), [4, false]);
  assert.deepEqual(key("%"), [34, true]);
});
test("touch releases even when native movement fails; stale frame cannot start input", async () => {
  const calls = [];
  const hid = { touch: async (...args) => { calls.push(args); if (args[0] === "move") throw Error("injected HID failure"); } };
  const action = { kind: "gesture", start: { x: 0.5, y: 0.7 }, end: { x: 0.5, y: 0.2 }, width: 100, height: 200 };
  await assert.rejects(input(hid, action, { width: 200, height: 100 }), /orientation/);
  assert.deepEqual(calls, []);
  await assert.rejects(input(hid, action, { width: 100, height: 200 }), /injected HID/);
  assert.deepEqual(calls.map(([phase]) => phase), ["begin", "move", "end"]);
  assert.deepEqual(calls[0], ["begin", 0.5, 0.7, 100, 200, 0]);
  assert.deepEqual(calls.at(-1), ["end", 0.5, 0.2, 100, 200, 0]);
});
test("a native refusal fails the action and releases any accepted touch", async () => {
  const point = { x: 0.5, y: 0.5 };
  const frame = { width: 100, height: 200 };
  for (const [refused, expected] of [
    ["begin", ["begin"]],
    ["move", ["begin", "move", "end"]],
    ["end", ["begin", "end"]],
  ]) {
    const calls = [];
    const hid = { touch: async (phase) => { calls.push(phase); return phase !== refused; } };
    const end = refused === "move" ? { x: 0.1, y: 0.2 } : point;
    await assert.rejects(input(hid, { kind: "gesture", start: point, end, ...frame }, frame), /refused touch/);
    assert.deepEqual(calls, expected);
  }
  await assert.rejects(input({ button: async () => false }, { kind: "button", button: "home" }), /refused Home/);
});
test("typing releases the modifier after a native failure and rejects Unicode before input", async () => {
  const calls = [];
  const hid = { key: async (phase, usage) => { calls.push([phase, usage]); if (usage === 4) throw Error("key failed"); } };
  await assert.rejects(input(hid, { kind: "type", text: "한글" }), /ASCII/);
  assert.deepEqual(calls, []);
  await assert.rejects(input(hid, { kind: "type", text: "A" }), /key failed/);
  assert.deepEqual(calls.at(-1), ["up", 225]);
});

test("paste sends one Command-V chord for Unicode and releases both keys after any failure", async () => {
  const expected = [["down", 227], ["down", 25], ["up", 25], ["up", 227]];
  for (const failAt of [-1, 0, 1, 2]) {
    const calls = [];
    const hid = { key: async (...args) => { calls.push(args); if (calls.length - 1 === failAt) throw Error("injected paste failure"); } };
    const result = input(hid, { kind: "paste", text: "한글 🙂\nsecond\tline" });
    if (failAt < 0) await result;
    else await assert.rejects(result, /injected paste failure/);
    assert.deepEqual(calls.at(-1), ["up", 227]);
    if (failAt !== 0) assert.deepEqual(calls, expected);
  }
});

test("paste refuses empty, oversized or control text before HID input", async () => {
  const calls = [];
  const hid = { key: async (...args) => calls.push(args) };
  for (const text of ["", "x".repeat(8193), "한".repeat(2731), "a\0b", "\x1b[2J", null]) {
    await assert.rejects(input(hid, { kind: "paste", text }), /Paste/);
  }
  assert.deepEqual(calls, []);
});

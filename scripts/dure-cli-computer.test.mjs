import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { devTreeEnvironment } from "./qa/lib/dev-tree-environment.mjs";

const cli = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

// Run the real CLI, but never let a regression type into or capture the desktop.
function run(args, fixture = {}) {
  const root = mkdtempSync(join(tmpdir(), "dure-computer-"));
  roots.push(root);
  const callsPath = join(root, "calls.jsonl");
  const inputPath = join(root, "input.jsonl");
  const preload = join(root, "desktop-stub.cjs");
  // The CLI runs a program by its full path, found on PATH: these are what it
  // finds, though the stub below answers before anything runs.
  const bin = join(root, "bin");
  mkdirSync(bin);
  for (const name of ["osascript", "screencapture"]) {
    writeFileSync(join(bin, name), "#!/bin/sh\nexit 1\n", { mode: 0o755 });
  }
  writeFileSync(preload, `
const cp = require("node:child_process");
const fs = require("node:fs");
const fixture = ${JSON.stringify(fixture)};
Object.defineProperty(process, "platform", { value: "darwin" });
cp.spawn = (command, args, options) => {
  const name = require("node:path").basename(command);
  if (command !== ${JSON.stringify(bin)} + "/" + name || name !== "osascript") {
    throw new Error("Unexpected background process: " + command);
  }
  fs.appendFileSync(${JSON.stringify(callsPath)}, JSON.stringify({ command: name, args, detached: Boolean(options?.detached) }) + "\\n");
  return { unref() {} };
};
cp.spawnSync = (command, args) => {
  if (command === "/bin/ps" && fixture.sessionBundle) {
    // The Hmux host runs from its own install and is reparented to launchd;
    // only the responsible app (pid 7000) runs from the fixture bundle.
    const bundle = require("node:path").join(process.env.HOME, fixture.sessionBundle);
    return { status: 0, stderr: "", stdout: process.pid + " 4242 node dure.mjs\\n4242 1 /fixture/hmux/bin/hmux-runtime internal-hmux-host\\n7000 1 " + bundle + "/Contents/MacOS/dure\\n" };
  }
  if (command === "/usr/bin/osascript" && fixture.sessionBundle) {
    return { status: 0, stderr: "", stdout: "7000\\n" };
  }
  const name = require("node:path").basename(command);
  if (command !== ${JSON.stringify(bin)} + "/" + name || (name !== "osascript" && name !== "screencapture")) {
    throw new Error("Unexpected child process: " + command);
  }
  fs.appendFileSync(${JSON.stringify(callsPath)}, JSON.stringify({ command: name, args }) + "\\n");
  if (fixture.timeout) {
    return { status: null, stdout: "", stderr: "", error: { code: "ETIMEDOUT" } };
  }
  if (args[0] === "-l") {
    let activePid = fixture.frontmostPid ?? 7;
    let postedCount = 0;
    let seconds = 0;
    let lockAttempts = 0;
    const record = (kind, value) => fs.appendFileSync(${JSON.stringify(inputPath)}, JSON.stringify({ kind, ...value }) + "\\n");
    const apps = fixture.desktop?.apps ?? [];
    const appleEventError = (message, errorNumber) =>
      Object.assign(new Error(message), errorNumber === undefined ? {} : { errorNumber });
    // As JXA: a filter answers for all its matches, and index 0 is the first.
    const matching = (selector) => {
      if (fixture.desktop.automation === false) {
        throw appleEventError("Not authorized to send Apple events to System Events.", -1743);
      }
      const matches = apps.filter((app) => Object.entries(selector).every(([key, value]) => app[key] === value));
      const first = matches[0] && { name: () => matches[0].name, unixId: () => matches[0].unixId,
        // As the real list: only a window picked by its index answers for itself.
        get windows() {
          if (fixture.desktop.accessibility === false) {
            throw appleEventError("osascript is not allowed assistive access.", -25211);
          }
          return matches[0].windows.map((window) => ({ properties: () => window }));
        } };
      return { 0: first, unixId: () => matches.map((app) => app.unixId), name: () => matches.map((app) => app.name) };
    };
    const events = {
      applicationProcesses: { whose: (selector) => {
        if (fixture.desktop) return matching(selector);
        if (selector.backgroundOnly === false) {
          if (fixture.appsError) {
            throw appleEventError(fixture.appsError.message ?? fixture.appsError, fixture.appsError.errorNumber);
          }
          return { name: () => fixture.visibleApps ?? ["Safari", "Notes"] };
        }
        if (selector.unixId) {
          const menuBarItems = { byName: (menu) => ({ menus: [{ menuItems: { byName: (item) => ({
            click() {
              if (fixture.menuError) {
                throw appleEventError(fixture.menuError.message ?? fixture.menuError, fixture.menuError.errorNumber);
              }
              record("menu", { pid: selector.unixId, menu, item });
            },
          }) } }] }) };
          return [{ menuBars: [{ menuBarItems }] }];
        }
        return { unixId: () => {
          if (fixture.resolveError) {
            throw appleEventError(fixture.resolveError.message ?? fixture.resolveError, fixture.resolveError.errorNumber);
          }
          record("resolve", selector);
          return fixture.pids ?? [42];
        } };
      } },
      keystroke: () => { throw new Error("Global input is forbidden"); },
      keyCode: () => { throw new Error("Global input is forbidden"); },
    };
    const array = (values) => ({ count: values.length, objectAtIndex: (i) => values[i] });
    const app = {
      AXWindows: fixture.windows ?? [],
      AXManualAccessibility: false,
      ...(fixture.appRole !== undefined ? { AXRole: fixture.appRole } : {}),
    };
    const wrapText = (value) => typeof value === "string"
      ? Object.assign(new String(value), { dataUsingEncoding: () => ({ bytes: value, length: value.length }) })
      : value;
    const native = Object.assign((value) => wrapText(value), {
      NSFileManager: { defaultManager: { createDirectoryAtPathWithIntermediateDirectoriesAttributesError() {} } },
      open: (directory) => { if (fixture.trackLock) record("lock", { directory }); return 3; },
      flock: () => ++lockAttempts <= (fixture.busy ?? 0) ? -1 : 0,
      close: () => { if (fixture.trackLock) record("release", {}); return 0; },
      CGEventSourceSecondsSinceLastEventType: () => fixture.typing ? 0 : (fixture.idle ?? 60) + seconds,
      AXIsProcessTrusted: () => fixture.trusted !== undefined ? fixture.trusted !== false : fixture.desktop?.accessibility !== false,
      AXUIElementCreateApplication: (pid) => { record("ax", { pid }); return app; },
      AXValueGetValue: (value, type, bytes) => { bytes.values = [value[0], 0, value[1]]; return true; },
      NSApplication: { sharedApplication: { setActivationPolicy: () => {} } },
      NSMakeRect: (x, y, width, height) => ({ origin: { x, y }, size: { width, height } }),
      NSScreen: { screens: { firstObject: { frame: { size: { height: 1080 } } } } },
      NSTextField: { labelWithString: (text) => ({ text, frame: { size: { width: 70 } } }) },
      NSFont: { boldSystemFontOfSize: () => ({}) },
      NSColor: { colorWithSRGBRedGreenBlueAlpha: () => ({}) },
      NSCursor: { arrowCursor: { image: {} } },
      NSImageView: { alloc: { initWithFrame: () => ({}) } },
      NSView: { alloc: { initWithFrame: () => ({ layer: {}, addSubview(label) { this.label = label.text; } }) } },
      NSPanel: { alloc: { initWithContentRectStyleMaskBackingDefer: (frame, style) => {
        const contentView = { addSubview(view) { if (view.label) this.label = view.label; } };
        return {
          contentView, setFrameOrigin() {},
          get orderFrontRegardless() {
            record("pointer", { style, origin: frame.origin, ignoresMouse: this.ignoresMouseEvents, label: contentView.label });
          },
          orderOut() { record("hide", {}); },
        };
      } } },
      AXUIElementGetPid: (element, pid) => { pid[0] = fixture.owner ?? 42; return 0; },
      AXUIElementCopyActionNames: (element, result) => {
        result[0] = { containsObject: (action) => element.AXRole === "AXCheckBox" && String(action) === "AXPress" };
        return 0;
      },
      AXUIElementPerformAction: (element, action) => {
        record("press", { target: element.hash, action: String(action) });
        if (fixture.takesFocus) activePid = 42;
        if (!fixture.ignore) element.AXValue = 1;
        return fixture.pressError ?? 0;
      },
      AXUIElementIsAttributeSettable: (element, name, result) => {
        result[0] = !fixture.readOnly && String(name) === "AXValue";
        return 0;
      },
      AXUIElementCopyAttributeValue: (element, name, result) => {
        const attr = String(name);
        if (fixture.axError) return fixture.axError;
        if (attr === "AXValue" && element.AXSubrole === "AXSecureTextField") throw Error("Read a secret");
        result[0] = element[attr];
        return result[0] === undefined ? -25205 : 0;
      },
      AXUIElementCopyMultipleAttributeValues: (element, names, options, result) => {
        if (fixture.axError) return fixture.axError;
        result[0] = array(names.map((name) => element[String(name)]));
        return 0;
      },
      AXUIElementCopyAttributeValues: (element, name, start, count, result) => {
        if (fixture.axError) return fixture.axError;
        result[0] = array((element[String(name)] ?? []).slice(start, start + count));
        return 0;
      },
      AXUIElementSetAttributeValue: (element, name, value) => {
        const attr = String(name);
        const unwrapped = value instanceof String ? value.valueOf() : value;
        record("set", { name: attr, value: unwrapped, target: element === app ? "app" : element.hash });
        if (fixture.setError) return fixture.setError;
        if (!fixture.ignore) element[attr] = unwrapped;
        if (element === app && fixture.fullWindows) app.AXWindows = fixture.fullWindows;
        return 0;
      },
      CFHash: (element) => element.hash,
      NSRunningApplication: { runningApplicationWithProcessIdentifier: (pid) => ({
        // As JXA answers: a nil app, and no bundle identifier.
        isNil: () => (fixture.noApp ?? []).includes(pid), terminated: false,
        bundleIdentifier: (fixture.bundles ?? {})[pid] === null ? undefined : (fixture.bundles ?? {})[pid] ?? "com.example.fixture",
        activationPolicy: (fixture.policies ?? {})[pid] ?? 0,
        activateWithOptions: () => { activePid = pid; record("activate", { pid }); return true; },
      }) },
      NSMutableData: { dataWithLength: () => {
        const data = { subdataWithRange: () => ({ base64EncodedStringWithOptions: () => "fixture-generation" }),
          getBytesRange: (into, offset) => { into[0] = data.values[offset / 4]; } };
        data.mutableBytes = data;
        return data;
      } },
      proc_pidinfo: () => 56, NSMakeRange: (offset) => offset,
      CGGetActiveDisplayList: (limit, ids, count) => {
        // An ID says nothing about the display's number.
        ids.values = fixture.desktop.displays.map((_display, index) => 90 - index);
        count[0] = ids.values.length;
        return fixture.desktop.displayListError ?? 0;
      },
      CGDisplayBounds: (id) => {
        const [x, y, width, height] = fixture.desktop.displays[90 - id];
        return { origin: { x, y }, size: { width, height } };
      },
      CGWindowListCopyWindowInfo: (options) => {
        // Without the on-screen-only option (1), also windows nothing shows.
        const all = apps.flatMap((app) => app.windows.map(({ position, size }) => [app.unixId, [...position, ...size]]));
        return [...(options & 1 ? [] : all), ...fixture.desktop.onScreen].map(([pid, [X, Y, Width, Height], window = {}]) => ({
          kCGWindowOwnerPID: pid, kCGWindowBounds: { X, Y, Width, Height }, kCGWindowLayer: 0, kCGWindowAlpha: 1, ...window,
        }));
      },
      responsibility_get_pid_responsible_for_pid: (pid) => (fixture.responsible ?? {})[pid] ?? pid,
      ...(fixture.automationStatuses ? (() => {
        let probeIndex = 0;
        return {
          AECreateDesc: () => 0,
          AEDisposeDesc: () => 0,
          AEDeterminePermissionToAutomateTarget: () =>
            fixture.automationStatuses[Math.min(probeIndex++, fixture.automationStatuses.length - 1)],
        };
      })() : {}),
      NSWorkspace: { sharedWorkspace: {
        frontmostApplication: { get processIdentifier() { return activePid; } },
        URLForApplicationWithBundleIdentifier: (bundleId) => ({ isNil: () => false, bundleId: String(bundleId) }),
        launchApplicationAtURLOptionsConfigurationError: (url, options) => {
          record("launch", { bundleId: url.bundleId, options });
          return {};
        },
      } },
      NSProcessInfo: { processInfo: {
        get systemUptime() { return seconds; },
        ...(fixture.macosVersion ? {
          operatingSystemVersion: {
            majorVersion: fixture.macosVersion[0],
            minorVersion: fixture.macosVersion[1],
            patchVersion: fixture.macosVersion[2] ?? 0,
          },
        } : {}),
      } },
      NSRunLoop: { currentRunLoop: { runUntilDate: (delay) => { seconds += delay; record("wait", { seconds: delay }); } } },
      NSDate: { dateWithTimeIntervalSinceNow: (seconds) => seconds },
      TISCopyCurrentASCIICapableKeyboardLayoutInputSource: () => ({}),
      TISGetInputSourceProperty: () => ({}),
      CFDataGetBytePtr: (value) => value,
      LMGetKbdType: () => 46,
      UCKeyTranslate: (layout, code, action, shifts, keyboard, options, dead, max, length, output) => {
        // Keypad 69 also produces "+", and Forward Delete (117) a control code.
        const plain = { 0: "a", 1: "s", 18: "1", 24: "=", 27: "-", 36: "\\r", 39: "'", 42: String.fromCharCode(92),
          48: "\\t", 49: " ", 69: "+", 117: String.fromCharCode(127) };
        if (fixture.alternateLayout) { delete plain[0]; plain[12] = "a"; }
        const shifted = { 18: "!", 24: "+", 39: '"' };
        const option = { 35: "π" };
        output.text = ({ 0: plain, 2: shifted, 8: option })[shifts]?.[code] ?? "";
        return 0;
      },
      NSString: { alloc: { initWithDataEncoding: (data) => data.text } },
      CGPreflightPostEventAccess: () => fixture.postAccess !== false,
      CGEventSourceCreate: () => ({}),
      CGEventCreateKeyboardEvent: (source, code, down) => ({ code, down }),
      CGEventSetFlags: (event, flags) => { event.flags = flags; },
      CGEventKeyboardSetUnicodeString: (event, length, text) => { event.text = text; },
      CGEventPostToPid: (pid, event) => {
        record("posted", { pid, ...event });
        if (++postedCount === fixture.loseFocusAfterEvents) activePid = 7;
      },
      CGEventSourceFlagsState: (state) => { record("flush", { state }); return 0; },
    });
    try {
    const unwrap = (value) => value instanceof String ? value.valueOf() : value;
    const stdout = require("node:vm").runInNewContext(args[3], {
      Application: () => events, $: native, Ref: () => ({}),
      ObjC: { import() {}, bindFunction() {}, unwrap, deepUnwrap: unwrap },
    });
    return { status: 0, stdout, stderr: "" };
    } catch (error) {
      return { status: 1, stdout: "", stderr: "execution error: " + error + "\\n" };
    }
  }
  return { status: 0, stdout: "", stderr: "" };
};
require("node:module").syncBuiltinESMExports();
`);
  const result = spawnSync(process.execPath, ["--require", preload, cli, ...args], {
    encoding: "utf8",
    timeout: 10_000,
    env: { ...devTreeEnvironment(root, "computer-test"), ...fixture.environment, PATH: `${bin}${delimiter}${process.env.PATH ?? ""}` },
  });
  expect(result.error).toBeUndefined();
  const calls = existsSync(callsPath)
    ? readFileSync(callsPath, "utf8").trim().split("\n").map(JSON.parse)
    : [];
  const inputs = existsSync(inputPath)
    ? readFileSync(inputPath, "utf8").trim().split("\n").map(JSON.parse)
    : [];
  return { ...result, calls, inputs };
}

const MODIFIER_KEYS = new Map([
  [55, ["command down", 0x100008]], [56, ["shift down", 0x20002]],
  [58, ["option down", 0x80020]], [59, ["control down", 0x40001]],
]);

// Read one flushed group of posted events back as the keystroke it presses,
// checking it is pressed like a keyboard: modifier keys down with growing
// flags, the key down and up with all of them, then modifiers up in reverse.
function readKeystroke(events) {
  const count = (events.length - 2) / 2;
  expect(Number.isInteger(count) && count >= 0).toBe(true);
  const [down, up] = events.slice(count, count + 2);
  const releases = events.slice(count + 2).reverse();
  const modifiers = events.slice(0, count).map((event, index) => {
    const [name] = MODIFIER_KEYS.get(event.code);
    expect(event).toEqual({ kind: "posted", pid: 42, code: event.code, down: true,
      flags: events.slice(0, index + 1).reduce((flags, { code }) => flags | MODIFIER_KEYS.get(code)[1], 0) });
    expect(releases[index]).toEqual({ kind: "posted", pid: 42, code: event.code, down: false,
      flags: index === 0 ? 0 : events[index - 1].flags });
    return name;
  });
  const flags = count === 0 ? 0 : events[count - 1].flags;
  expect(down).toMatchObject({ kind: "posted", pid: 42, down: true, flags });
  expect(up).toEqual({ ...down, down: false });
  return down.text === undefined ? { code: down.code, modifiers } : { code: down.code, modifiers, text: down.text };
}

function keystrokesOf(inputs) {
  const keystrokes = [];
  let posted = [];
  for (const input of inputs) {
    if (input.kind === "posted") posted.push(input);
    if (input.kind !== "flush") continue;
    expect(input.state).toBe(1);
    keystrokes.push(readKeystroke(posted));
    posted = [];
  }
  expect(posted).toEqual([]);
  return keystrokes;
}

function expectInput(args, keystrokes) {
  const result = run(["computer", ...args]);
  expect(result).toMatchObject({ status: 0, stderr: "" });
  expect(result.calls).toHaveLength(1);
  expect(result.inputs.some(({ kind }) => kind === "activate")).toBe(args.includes("--foreground"));
  expect(keystrokesOf(result.inputs)).toEqual(keystrokes);
  return result;
}

function expectText(args, text) {
  const result = expectInput(args, expect.any(Array));
  expect(keystrokesOf(result.inputs).map((keystroke) => keystroke.text).join("")).toBe(text);
  return result;
}

function expectScript(args, fragment) {
  const result = run(["computer", ...args]);
  expect(result).toMatchObject({ status: 0, stderr: "" });
  expect(result.calls).toHaveLength(1);
  expect(result.calls[0].command).toBe("osascript");
  expect(result.calls[0].args[1]).toContain(fragment);
  return result.calls[0].args[1];
}

describe("dure computer input", () => {
  it.each([
    ["type", "Notes", "hello", "world"],
    ["type", "--app", "Notes", "hello", "world"],
    ["type", "Notes", "--text", "hello world"],
    ["type", "--app", "Notes", "--text", "hello world"],
  ])("preserves all text: %j", (...args) => {
    const result = expectText(args, "hello world");
    expect(result.inputs).toContainEqual({ kind: "resolve", name: "Notes" });
  });

  it("preserves Unicode, whitespace, quotes and backslashes in text", () => {
    expectText(
      ["type", "--app", "Notes", "--text", '  한글 😀 "QA" \\ path\nnext  '],
      '  한글 😀 "QA" \\ path\nnext  ',
    );
  });

  it.each([
    ["type", "Notes", "--", "--help", "--json"],
    ["type", "--app", "Notes", "--", "--help", "--json"],
  ])("preserves literal flags after --: %j", (...args) => {
    expectText(args, "--help --json");
  });

  it.each([
    ["key", "Notes", "cmd+s"],
    ["key", "--app", "Notes", "cmd+s"],
    ["key", "Notes", "--key", "cmd+s"],
    ["key", "--app", "Notes", "--key", "cmd+s"],
  ])("accepts positional and explicit key arguments: %j", (...args) => {
    expectInput(args, [{ code: 1, modifiers: ["command down"] }]);
  });

  it.each([
    ["ctrl+shift+return", { code: 36, modifiers: ["control down", "shift down"] }],
    ["COMMAND+OPT+LEFT", { code: 123, modifiers: ["command down", "option down"] }],
    ["alt+tab", { code: 48, modifiers: ["option down"] }],
    ["backspace", { code: 51, modifiers: [] }],
    // The main-keyboard key, never the keypad key that also produces it.
    ["+", { code: 24, modifiers: ["shift down"] }],
    ["cmd+plus", { code: 24, modifiers: ["command down", "shift down"] }],
    ["-", { code: 27, modifiers: [] }],
    ['"', { code: 39, modifiers: ["shift down"] }],
    ["shift+'", { code: 39, modifiers: ["shift down"] }],
    ["\\", { code: 42, modifiers: [] }],
    ["π", { code: 35, modifiers: ["option down"] }],
  ])("encodes supported key %s", (key, keystroke) => {
    expectInput(["key", "Notes", key], [keystroke]);
  });

  it("presses chord modifiers as their own keys, as a keyboard does", () => {
    const result = expectInput(["key", "--pid", "42", "ctrl+a"], [{ code: 0, modifiers: ["control down"] }]);
    expect(result.inputs.filter(({ kind }) => kind === "posted" || kind === "flush")).toEqual([
      { kind: "posted", pid: 42, code: 59, down: true, flags: 0x40001 },
      { kind: "posted", pid: 42, code: 0, down: true, flags: 0x40001 },
      { kind: "posted", pid: 42, code: 0, down: false, flags: 0x40001 },
      { kind: "posted", pid: 42, code: 59, down: false, flags: 0 },
      { kind: "flush", state: 1 },
    ]);
  });

  it("types each character on its layout key, pressing Shift as a key", () => {
    expectInput(["type", "--pid", "42", "--text", 'a"1!+ \n\t'], [
      { code: 0, modifiers: [], text: "a" },
      { code: 39, modifiers: ["shift down"], text: '"' },
      { code: 18, modifiers: [], text: "1" },
      { code: 18, modifiers: ["shift down"], text: "!" },
      { code: 24, modifiers: ["shift down"], text: "+" },
      { code: 49, modifiers: [], text: " " },
      { code: 36, modifiers: [], text: "\n" },
      { code: 48, modifiers: [], text: "\t" },
    ]);
  });

  it("sends text without an unmodified or Shift key as Unicode on key code 0", () => {
    expectInput(["type", "--pid", "42", "--text", "π한😀\u007f"], [
      { code: 0, modifiers: [], text: "π" },
      { code: 0, modifiers: [], text: "한" },
      { code: 0, modifiers: [], text: "😀" },
      { code: 0, modifiers: [], text: "\u007f" },
    ]);
  });

  it("keeps the process alive after the last flush so the target receives the events", () => {
    const result = expectInput(["key", "--pid", "42", "return"], [{ code: 36, modifiers: [] }]);
    const flush = result.inputs.findIndex(({ kind }) => kind === "flush");
    expect(result.inputs.slice(flush + 1)).toContainEqual({ kind: "wait", seconds: 0.05 });
  });

  it.each([
    ["menu", "Notes", "File", "New Note"],
    ["menu", "--app", "Notes", "File", "New Note"],
  ])("accepts menu arguments: %j", (...args) => {
    const result = run(["computer", ...args]);
    expect(result).toMatchObject({ status: 0, stderr: "" });
    expect(result.calls.map(({ command }) => command)).toEqual(["osascript"]);
    expect(result.inputs.filter(({ kind }) => kind !== "wait")).toEqual([
      { kind: "resolve", name: "Notes" },
      { kind: "menu", pid: 42, menu: "File", item: "New Note" },
    ]);
  });

  it.each([
    [[], "computer_app_not_running"],
    [[42, 43], "computer_app_ambiguous"],
  ])("clicks no menu unless one process has the name (%j)", (pids, code) => {
    const result = run(["computer", "menu", "Notes", "File", "New Note"], { pids });
    expect(result.status).not.toBe(0);
    expect(result.stderr).toContain(code);
    expect(result.inputs.some(({ kind }) => kind === "menu")).toBe(false);
  });

  it("clicks the menu of an app with no bundle identifier", () => {
    const result = run(["computer", "menu", "Tool", "File", "Open"], { bundles: { 42: null } });
    expect(result).toMatchObject({ status: 0, stderr: "" });
    expect(result.inputs).toContainEqual({ kind: "menu", pid: 42, menu: "File", item: "Open" });
  });

  it.each(["io.hebbian.ade", "io.hebbian.ade.dev.a1b2"])("clicks no menu of Dure's own app (%s)", (menuBundle) => {
    const result = run(["computer", "menu", "Dure", "File", "New Window"], { bundles: { 42: menuBundle } });
    expect(result.status).not.toBe(0);
    expect(result.stderr).toContain("computer_target_refused");
    expect(result.calls).toHaveLength(1);
    expect(result.inputs.some(({ kind }) => kind === "menu")).toBe(false);
  });

  it.each([
    ["activate", "Notes"],
    ["activate", "--app", "Notes"],
  ])("preserves app activation syntax: %j", (...args) => {
    const result = run(["computer", ...args]);
    expect(result).toMatchObject({ status: 0, stderr: "" });
    expect(result.inputs).toContainEqual({ kind: "activate", pid: 42 });
    expect(result.inputs.some(({ kind }) => kind === "posted")).toBe(false);
  });

  it("selects a PID without resolving or launching an app by name", () => {
    const result = expectText(["type", "--pid", "42", "hello"], "hello");
    expect(result.inputs).not.toContainEqual(expect.objectContaining({ kind: "resolve" }));
    expect(result.inputs.some(({ kind }) => kind === "activate")).toBe(false);
    expect(result.stdout).toContain("background");
  });

  it.each([
    ["type", "--pid", "42", "hello", "--foreground"],
    ["type", "--foreground", "--app", "Notes", "--text", "hello"],
  ])("activates only for explicit foreground input: %j", (...args) => {
    const result = expectText(args, "hello");
    expect(result.inputs).toContainEqual({ kind: "activate", pid: 42 });
    expect(result.stdout).toContain("foreground");
  });

  it("supports explicit foreground keys", () => {
    expectInput(["key", "Notes", "--foreground", "cmd+s"], [{ code: 1, modifiers: ["command down"] }]);
  });

  it("keeps targeting the same background app when foreground focus changes", () => {
    const result = run(["computer", "type", "--pid", "42", "한글"], { frontmostPid: 8, loseFocusAfterEvents: 2 });
    expect(result.status).toBe(0);
    expect(result.inputs.some(({ kind }) => kind === "activate")).toBe(false);
    expect(keystrokesOf(result.inputs)).toEqual([
      { code: 0, modifiers: [], text: "한" }, { code: 0, modifiers: [], text: "글" },
    ]);
  });

  it("uses the selected layout instead of assuming US letter positions", () => {
    const result = run(["computer", "key", "--pid", "42", "cmd+a"], { alternateLayout: true });
    expect(result.status).toBe(0);
    expect(keystrokesOf(result.inputs)).toEqual([{ code: 12, modifiers: ["command down"] }]);
  });

  it("stops between Unicode characters when focus changes, without retrying", () => {
    const result = run(["computer", "type", "--pid", "42", "--foreground", "한글"], { loseFocusAfterEvents: 2 });
    expect(result.status).toBe(1);
    expect(result.stderr).toContain("computer_input_unconfirmed");
    expect(result.inputs.filter(({ kind }) => kind === "posted")).toEqual([
      { kind: "posted", pid: 42, code: 0, down: true, flags: 0, text: "한" },
      { kind: "posted", pid: 42, code: 0, down: false, flags: 0, text: "한" },
    ]);
  });

  it.each([
    ["a Dure app picked by PID", ["type", "--pid", "42", "hello"], { bundles: { 42: "io.hebbian.ade" } }],
    ["a channel build picked by PID", ["key", "--pid", "42", "return"], { bundles: { 42: "io.hebbian.ade.dev.a1b2" } }],
    ["a WebKit helper Dure is responsible for", ["key", "--pid", "42", "return"],
      { bundles: { 42: "com.apple.WebKit.WebContent", 77: "io.hebbian.ade" }, responsible: { 42: 77 } }],
    ["a helper with no app of its own Dure is responsible for", ["type", "--pid", "42", "hello"],
      { bundles: { 42: null, 77: "io.hebbian.ade.release.c3d4" }, policies: { 42: 2 }, responsible: { 42: 77 } }],
    ["any app's WebKit helper", ["type", "--pid", "42", "hello"],
      { bundles: { 42: "com.apple.WebKit.WebContent", 77: "com.apple.Safari" }, responsible: { 42: 77 } }],
    ["a Dure app picked by name", ["key", "--app", "Dure", "return"], { bundles: { 42: "io.hebbian.ade" } }],
    ["a Dure app to activate", ["activate", "--app", "Dure"], { bundles: { 42: "io.hebbian.ade" } }],
    ["a Dure app in the foreground", ["type", "--app", "Dure", "--foreground", "hello"], { bundles: { 42: "io.hebbian.ade" } }],
  ])("sends nothing to %s", (_name, args, fixture) => {
    const result = run(["computer", ...args], fixture);
    expect(result.status).toBe(1);
    expect(result.stderr).toContain("computer_target_refused");
    expect(result.inputs.some(({ kind }) => kind === "posted" || kind === "activate")).toBe(false);
  });

  it("sends nothing where the app responsible for the process can't be read", () => {
    const result = run(["computer", "type", "--pid", "42", "hello"], { responsible: { 42: -1 } });
    expect(result.status).toBe(1);
    expect(result.stderr).toContain("computer_identity_unavailable");
    expect(result.inputs.some(({ kind }) => kind === "posted")).toBe(false);
  });

  it.each([
    ["an app with its own bundle that a Dure terminal started", { bundles: { 42: "io.example.qa-receiver", 77: "io.hebbian.ade" }, responsible: { 42: 77 } }],
    ["an app with no bundle that a Dure terminal started", { bundles: { 42: null, 77: "io.hebbian.ade" }, policies: { 42: 0 }, responsible: { 42: 77 } }],
    ["an app whose responsible process is no app", { noApp: [77], responsible: { 42: 77 } }],
  ])("still sends to %s", (_name, fixture) => {
    const result = run(["computer", "type", "--pid", "42", "hello"], fixture);
    expect(result).toMatchObject({ status: 0, stderr: "" });
    expect(result.inputs.some(({ kind }) => kind === "posted")).toBe(true);
  });

  it("does not post events when native input permission is denied", () => {
    const result = run(["computer", "type", "--pid", "42", "blocked"], { postAccess: false });
    expect(result.status).toBe(1);
    expect(result.stderr).toContain("Accessibility permission");
    expect(result.inputs.some(({ kind }) => kind === "posted")).toBe(false);
  });

  it("names the Dure copy macOS checks when this session's input permission is denied", () => {
    const result = run(["computer", "type", "--pid", "42", "blocked"], {
      postAccess: false,
      sessionBundle: "Library/Application Support/Dure/App Backups/Dure-0.2.39-test.app",
    });
    expect(result.status).toBe(1);
    expect(result.stderr).toContain("Accessibility permission");
    expect(result.stderr).toMatch(
      /macOS checks this permission against the Dure copy that started this session: \/.*\/App Backups\/Dure-0\.2\.39-test\.app \(unknown version\)\./,
    );
    expect(result.stderr).toContain("That copy is a retained backup, not the installed app");
    expect(result.stderr).toContain("start a new session from the installed app");
    expect(result.inputs.some(({ kind }) => kind === "posted")).toBe(false);
  });

  it("rejects a character unavailable in the keyboard layout without input", () => {
    const result = run(["computer", "key", "--pid", "42", "한"]);
    expect(result.status).toBe(1);
    expect(result.stderr).toContain("Use type for Unicode text");
    expect(result.inputs.some(({ kind }) => kind === "posted")).toBe(false);
  });

  it.each(["capture.png", "--help"])("keeps screenshot path %j out of OS options", (path) => {
    const result = run(["computer", "screenshot", "--", path]);
    expect(result).toMatchObject({
      status: 0,
      stderr: "",
      stdout: `${path}\n`,
      calls: [{ command: "screencapture", args: ["-x", resolve(path)] }],
    });
  });

  it("keeps apps available without a registry", () => {
    const result = run(["computer", "apps"], { visibleApps: ["Safari", "Notes"] });
    expect(result).toMatchObject({ status: 0, stderr: "", stdout: "Safari\nNotes\n" });
    expect(result.calls).toHaveLength(1);
    expect(result.calls[0].command).toBe("osascript");
  });
});

// Three displays: the main one, one below it, and one to its left.
const DISPLAYS = [[0, 0, 1920, 1080], [66, 1080, 1728, 1117], [-1920, 0, 1920, 1080]];
const window = (name, [x, y, width, height]) => ({ name, position: [x, y], size: [width, height] });
const ON_MAIN = [100, 100, 800, 600];
const ON_SECOND = [200, 1200, 800, 600];
const ON_THIRD = [-1800, 50, 800, 600];

/** A desktop whose frontmost app is Safari, with Notes behind it. */
function desktop({ displays = DISPLAYS, safari = [["Docs", ON_MAIN]], notes = [["Ideas", ON_THIRD]], onScreen, ...overrides } = {}) {
  return { desktop: {
    displays,
    apps: [
      { name: "Safari", unixId: 41, frontmost: true, windows: safari.map(([name, bounds]) => window(name, bounds)) },
      { name: "Notes", unixId: 42, frontmost: false, windows: notes.map(([name, bounds]) => window(name, bounds)) },
    ],
    onScreen: onScreen ?? [...safari.map(([, bounds]) => [41, bounds]), ...notes.map(([, bounds]) => [42, bounds])],
    ...overrides,
  } };
}

describe("dure computer state", () => {
  it("lists every display by its number with the app's windows on it", () => {
    const result = run(["computer", "state"], desktop({ safari: [["Docs, draft", ON_SECOND], ["Inbox", ON_MAIN], ["News", ON_SECOND]] }));
    expect(result).toMatchObject({ status: 0, stderr: "" });
    expect(result.stdout).toBe([
      "frontmost: Safari",
      "windows(Safari): Docs, draft, Inbox, News",
      'display 1 (main, 1920x1080): "Inbox"',
      'display 2 (1728x1117): "Docs, draft", "News"',
      "display 3 (1920x1080)",
      "",
    ].join("\n"));
  });

  it("tells two windows with one title and one size apart", () => {
    const result = run(["computer", "state"], desktop({ safari: [["New Tab", ON_SECOND], ["New Tab", ON_MAIN]] }));
    expect(result.stdout).toContain('display 1 (main, 1920x1080): "New Tab"\ndisplay 2 (1728x1117): "New Tab"\n');
  });

  it("places only one of two windows with the same bounds when one is not shown", () => {
    const result = run(["computer", "state"], desktop({ safari: [["Here", ON_MAIN], ["Elsewhere", ON_MAIN]], onScreen: [[41, ON_MAIN]] }));
    expect(result.stdout).toContain('display 1 (main, 1920x1080): "Here"\n');
    expect(result.stdout).toContain('on no display: "Elsewhere"\n');
  });

  it("reads the windows of --app, whichever app is in front", () => {
    const result = run(["computer", "state", "--app", "Notes"], desktop());
    expect(result).toMatchObject({ status: 0, stderr: "" });
    expect(result.stdout).toContain("frontmost: Safari\nwindows(Notes): Ideas\n");
    expect(result.stdout).toContain('display 3 (1920x1080): "Ideas"\n');
  });

  it("puts a window across two displays on the one that shows most of it", () => {
    const result = run(["computer", "state"], desktop({ safari: [["Wide", [-300, 100, 1000, 600]]] }));
    expect(result.stdout).toContain('display 1 (main, 1920x1080): "Wide"\n');
    expect(result.stdout).toContain("display 3 (1920x1080)\n");
  });

  it("names no display for a window that is not on screen, though it keeps a position", () => {
    const result = run(["computer", "state"], desktop({ safari: [["Docs", ON_MAIN], ["Hidden", ON_THIRD]], onScreen: [[41, ON_MAIN], [42, ON_THIRD]] }));
    expect(result.stdout).toContain('display 1 (main, 1920x1080): "Docs"\n');
    expect(result.stdout).toContain("display 3 (1920x1080)\n");
    expect(result.stdout).toContain('on no display: "Hidden"\n');
  });

  it("places a window at any level, as one kept above the Dock", () => {
    const result = run(["computer", "state"], desktop({ safari: [["Movie", ON_MAIN]], onScreen: [[41, ON_MAIN, { kCGWindowLayer: 25 }]] }));
    expect(result.stdout).toContain('display 1 (main, 1920x1080): "Movie"\n');
    expect(result.stdout).not.toContain("on no display");
  });

  it("lists the displays also when the app has no window", () => {
    const result = run(["computer", "state"], desktop({ safari: [] }));
    expect(result.stdout).toBe("frontmost: Safari\ndisplay 1 (main, 1920x1080)\ndisplay 2 (1728x1117)\ndisplay 3 (1920x1080)\n");
  });

  it("says that the app isn't running", () => {
    const result = run(["computer", "state", "--app", "Pages"], desktop());
    expect(result).toMatchObject({ status: 1, stdout: "" });
    expect(result.stderr).toContain("computer_app_not_running");
  });

  it("prints no state when the windows can't be read", () => {
    const result = run(["computer", "state"], desktop({ accessibility: false }));
    expect(result).toMatchObject({ status: 1, stdout: "" });
    expect(result.stderr).toContain("assistive access");
    expect(result.stderr).toContain("Accessibility permission");
  });

  it("names Automation when macOS refuses System Events itself", () => {
    const result = run(["computer", "screenshot", "--app", "Notes"], desktop({ automation: false }));
    expect(result).toMatchObject({ status: 1, stdout: "" });
    expect(result.stderr).toContain("Automation permission");
    expect(result.stderr).not.toContain("Accessibility");
  });

  it("asks for no permission when the failure is another one", () => {
    const result = run(["computer", "screenshot", "--display", "2"], desktop({ displayListError: 1001 }));
    expect(result).toMatchObject({ status: 1, stdout: "" });
    expect(result.stderr).toContain("The displays could not be read.");
    expect(result.stderr).not.toContain("permission");
  });
});

describe("dure computer screenshot of a chosen display", () => {
  const captures = ({ calls }) => calls.filter(({ command }) => command === "screencapture").map(({ args }) => args);

  it.each([
    ["--display", ["--display", "2"], ["-D", "2"]],
    ["the only window's display", ["--app", "Notes"], ["-D", "3"]],
    ["a literal path after --", ["--display", "3", "--"], ["-D", "3"]],
  ])("captures by %s", (_name, options, display) => {
    const result = run(["computer", "screenshot", ...options, "shot.png"], desktop());
    expect(result).toMatchObject({ status: 0, stderr: "", stdout: "shot.png\n" });
    expect(captures(result)).toEqual([["-x", ...display, resolve("shot.png")]]);
  });

  it("captures the display of the app's front window, without Accessibility", () => {
    const result = run(["computer", "screenshot", "--app", "Safari", "shot.png"], desktop({
      accessibility: false,
      onScreen: [[42, ON_THIRD], [41, ON_SECOND], [41, ON_MAIN]],
    }));
    expect(result).toMatchObject({ status: 0, stderr: "" });
    expect(captures(result)).toEqual([["-x", "-D", "2", resolve("shot.png")]]);
  });

  it("passes over what is no window of the app: an invisible one, and its menu bar item", () => {
    const result = run(["computer", "screenshot", "--app", "Safari", "shot.png"], desktop({
      onScreen: [[41, ON_MAIN, { kCGWindowLayer: 25 }], [41, ON_MAIN, { kCGWindowAlpha: 0 }], [41, ON_THIRD, { kCGWindowLayer: 3 }]],
    }));
    expect(captures(result)).toEqual([["-x", "-D", "3", resolve("shot.png")]]);
  });

  it("finds the front window among several processes of one name", () => {
    const fixture = desktop({ onScreen: [[43, ON_SECOND], [41, ON_MAIN]] });
    fixture.desktop.apps.push({ name: "Safari", unixId: 43, frontmost: false, windows: [] });
    expect(captures(run(["computer", "screenshot", "--app", "Safari", "shot.png"], fixture))).toEqual([["-x", "-D", "2", resolve("shot.png")]]);
  });

  it.each([
    ["a display that isn't there", ["--display", "4"], "computer_display_not_found", "This Mac has 3"],
    ["an app that isn't running", ["--app", "Pages"], "computer_app_not_running", "Pages"],
    ["an app with no window on a display", ["--app", "Notes"], "computer_window_not_on_display", "Notes"],
  ])("captures nothing for %s", (_name, options, code, detail) => {
    const result = run(["computer", "screenshot", ...options], desktop({ onScreen: [[41, ON_MAIN]] }));
    expect(result).toMatchObject({ status: 1, stdout: "" });
    expect(result.stderr).toContain(code);
    expect(result.stderr).toContain(detail);
    expect(captures(result)).toEqual([]);
  });
});

describe("dure computer window", () => {
  it.each([["--app", "Notes"], ["--pid", "42"]])("captures only the covered window by %s", (option, target) => {
    const result = run(["computer", "window", option, target, "--", "--help"], desktop({
      accessibility: false,
      onScreen: [[41, ON_MAIN, { kCGWindowNumber: 12 }], [42, ON_MAIN, { kCGWindowLayer: 25, kCGWindowNumber: 13 }],
        [42, ON_MAIN, { kCGWindowNumber: 14 }], [42, ON_SECOND, { kCGWindowNumber: 15 }]],
    }));
    expect(result).toMatchObject({ status: 0, stdout: "--help\n" });
    expect(result.calls.slice(1)).toEqual([{ command: "screencapture", args: ["-x", "-a", "-o", "-l", "14", resolve("--help")] }]);
    expect(result.inputs).toEqual([]);
  });

  it.each([[], [[42, ON_MAIN]], [[42, ON_MAIN, { kCGWindowNumber: 0 }]],
    [[42, ON_MAIN, { kCGWindowNumber: 45, kCGWindowAlpha: 0 }]]])("never widens a missing window to a display", (...onScreen) => {
    const result = run(["computer", "window", "--app", "Notes"], desktop({ onScreen }));
    expect(result).toMatchObject({ status: 1, stdout: "" });
    expect(result.stderr).toContain("computer_window_not_on_display");
    expect(result.calls.some(({ command }) => command === "screencapture")).toBe(false);
  });

  it("does not pick among identically named apps", () => {
    const fixture = desktop();
    fixture.desktop.apps.push({ name: "Notes", unixId: 43, windows: [] });
    const result = run(["computer", "window", "--app", "Notes"], fixture);
    expect(result.stderr).toContain("computer_app_ambiguous");
    expect(result.calls).toHaveLength(1);
  });
});

const axWindow = (...children) => ({ AXRole: "AXWindow", hash: 1, AXChildren: children });
const toggle = { AXRole: "AXCheckBox", AXTitle: "Show", AXEnabled: true, AXValue: 0, hash: 2 };
const field = { AXRole: "AXTextField", AXDescription: "Name", AXEnabled: true, AXValue: "before", hash: 3 };
const controls = { windows: [axWindow(toggle, field)] };

describe("dure computer input coordination", () => {
  it.each([
    ["press", "--pid", "42", "Show"], ["fill", "--app", "Notes", "Name", "after"],
    ["key", "Notes", "return"], ["type", "--pid", "42", "hello"], ["menu", "Notes", "File", "New Note"],
    ["tree", "--app", "Notes", "--full"],
  ])("waits for the PID lock and a typing pause before %s", (...args) => {
    const ax = ["press", "fill", "tree"].includes(args[0]) ? controls : {};
    const result = run(["computer", ...args], { ...ax, busy: 2, trackLock: true, frontmostPid: 42, idle: 1 });
    expect(result).toMatchObject({ status: 0, stderr: "" });
    const order = result.inputs.map(({ kind }) => kind);
    const firstAction = order.findIndex((kind) => ["press", "set", "posted", "menu"].includes(kind));
    expect(firstAction).toBeGreaterThan(order.indexOf("lock"));
    expect(result.inputs.find(({ kind }) => kind === "lock").directory).toMatch(/computer-input\/42$/);
    expect(result.inputs.slice(0, firstAction).reduce((sum, input) => sum + (input.seconds ?? 0), 0)).toBeGreaterThanOrEqual(1);
    expect(order.at(-1)).toBe("release");
  });

  it("lets a person type elsewhere while acting on a different app", () => {
    const result = run(["computer", "press", "--pid", "42", "Show"], { ...controls, typing: true, frontmostPid: 7 });
    expect(result.status).toBe(0);
    expect(result.inputs.some(({ seconds }) => seconds === 0.1)).toBe(false);
  });

  it.each([{ busy: 500 }, { typing: true }])("leaves a busy app untouched and releases the descriptor", (fixture) => {
    const result = run(["computer", "fill", "--app", "Notes", "Name", "after"],
      { ...controls, trackLock: true, frontmostPid: 42, ...fixture });
    expect(result.status).toBe(1);
    expect(result.inputs.filter(({ kind }) => ["posted", "set", "activate", "release"].includes(kind))).toEqual([{ kind: "release" }]);
  });

  it("never locks or waits to read a tree", () => {
    const result = run(["computer", "tree", "--pid", "42"], { ...controls, trackLock: true, frontmostPid: 42, typing: true });
    expect(result.status).toBe(0);
    expect(result.inputs.some(({ kind }) => kind === "lock")).toBe(false);
  });
});

describe("dure computer tree", () => {
  it("reads just the first window without writing, escaping data and skipping protected values", () => {
    const secret = { ...field, AXSubrole: "AXSecureTextField", AXValue: "secret", hash: 4 };
    const result = run(["computer", "tree", "--app", "Notes"], {
      windows: [axWindow(toggle, { ...field, AXValue: "one\ntwo" }, secret), axWindow({ ...field, AXValue: "other" })],
    });
    expect(result).toMatchObject({ status: 0, stderr: "" });
    expect(result.stdout.trim().split("\n").map(JSON.parse)).toMatchObject([
      { id: "@0-1", role: "AXWindow" },
      { id: "@0.0-2", role: "AXCheckBox", title: "Show", value: 0, enabled: true },
      { id: "@0.1-3", label: "Name", value: "one\ntwo" },
      { id: "@0.2-4", value: null },
    ]);
    expect(result.inputs.filter(({ kind }) => !["resolve", "ax", "wait"].includes(kind))).toEqual([]);
  });

  it("bounds a wide tree, including its strings", () => {
    const long = { ...field, AXValue: "x".repeat(300) };
    const result = run(["computer", "tree", "--pid", "42"], { windows: [axWindow(...Array(280).fill(long))] });
    expect(result.stdout.trim().split("\n")).toHaveLength(257);
    expect(result.stdout).toContain("Tree truncated");
    expect(result.stdout).not.toContain("x".repeat(160));
  });

  it("enables only manual accessibility on the selected app when explicitly asked", () => {
    const result = run(["computer", "tree", "--app", "Notes", "--full"], {
      windows: [axWindow()], fullWindows: controls.windows,
    });
    expect(result.status).toBe(0);
    expect(result.stdout).toContain("Turned on full accessibility for Notes. It stays on until the app quits.");
    expect(result.stdout).toContain("AXCheckBox");
    expect(result.inputs.filter(({ kind }) => ["ax", "set", "activate"].includes(kind))).toEqual([
      { kind: "ax", pid: 42 }, { kind: "set", name: "AXManualAccessibility", value: true, target: "app" },
    ]);
  });

  it.each([
    [[], { windows: [] }, "no accessible window"],
    [[], { ...controls, trusted: false }, "Accessibility permission"],
    [["--full"], { ...controls, setError: -25205 }, "without --full"],
    [["--full"], { ...controls, bundles: { 42: "io.hebbian.ade" } }, "computer_target_refused"],
  ])("reports unavailable controls or settings without activating", (options, fixture, error) => {
    const result = run(["computer", "tree", "--pid", "42", ...options], fixture);
    expect(result).toMatchObject({ status: 1, stdout: "" });
    expect(result.stderr).toContain(error);
    expect(result.inputs.filter(({ kind }) => kind === "set")).toHaveLength(fixture.setError ? 1 : 0);
    expect(result.inputs.some(({ kind }) => kind === "activate")).toBe(false);
  });
});

describe("dure computer background Accessibility input", () => {
  const effects = (result) => result.inputs.filter(({ kind }) => !["wait", "resolve", "ax"].includes(kind));
  const positioned = { windows: [axWindow({ ...toggle, AXPosition: [-300, 160], AXSize: [100, 30] })] };
  it("draws a nonactivating click-through pointer on the control and removes it even after unconfirmed input", () => {
    const result = run(["computer", "press", "--pid", "42", "Show"], { ...positioned, ignore: true });
    expect(result.status).toBe(1);
    expect(effects(result)).toEqual([
      { kind: "pointer", style: 128, origin: { x: -250, y: 861 }, ignoresMouse: true, label: expect.stringContaining("Dure") },
      { kind: "press", target: 2, action: "AXPress" },
      { kind: "hide" },
    ]);
  });

  it.each([[["--no-pointer"], {}], [[], { DURE_COMPUTER_POINTER: "0" }]])("can hide the agent pointer", (flags, environment) => {
    const result = run(["computer", "press", "--pid", "42", ...flags, "Show"], { ...positioned, environment });
    expect(result.status).toBe(0);
    expect(effects(result)).toEqual([{ kind: "press", target: 2, action: "AXPress" }]);
  });
  it.each(["Show", "@0.0-2"])("presses %s exactly once, even with a lost reply", (selector) => {
    const result = run(["computer", "press", "--app", "Notes", selector], { ...controls, pressError: -25204 });
    expect(result).toMatchObject({ status: 0, stderr: "" });
    expect(effects(result)).toEqual([{ kind: "press", target: 2, action: "AXPress" }]);
  });

  it.each(["", "one two\n한글", "--help"])("replaces the exact field value with %j", (value) => {
    const result = run(["computer", "fill", "--pid", "42", "--", "Name", value], controls);
    expect(result).toMatchObject({ status: 0, stderr: "" });
    expect(effects(result)).toEqual([{ kind: "set", target: 3, name: "AXValue", value }]);
  });

  it("does not rewrite an already correct field", () => {
    const result = run(["computer", "fill", "--pid", "42", "@0.1-3", "before"], controls);
    expect(result.status).toBe(0);
    expect(effects(result)).toEqual([]);
  });

  it.each([
    [["press", "Show"], { ignore: true }, "no change"],
    [["press", "Show"], { takesFocus: true }, "came forward"],
    [["fill", "Name", "new"], { ignore: true }, "did not retain"],
    [["fill", "Name", "new"], { setError: -25204 }, "did not confirm"],
  ])("reports unconfirmed %j without repeating or falling back", ([sub, ...payload], fixture, reason) => {
    const result = run(["computer", sub, "--app", "Notes", ...payload], { ...controls, ...fixture });
    expect(result).toMatchObject({ status: 1, stdout: "" });
    expect(result.stderr).toContain("computer_input_unconfirmed");
    expect(result.stderr).toContain(reason);
    expect(effects(result)).toHaveLength(1);
  });

  it.each([
    [["press", "Show"], { windows: [axWindow(toggle, { ...toggle, hash: 7 })] }],
    [["press", "@0.0-2"], { windows: [axWindow({ ...toggle, hash: 9 })] }],
    [["press", "Show"], { windows: [axWindow({ ...toggle, AXEnabled: false })] }],
    [["press", "Show"], { owner: 43 }],
    [["press", "Name"], {}],
    [["fill", "Name", "hi"], { readOnly: true }],
    [["fill", "Show", "hi"], {}],
    [["fill", "Name", "hi"], { windows: [axWindow({ ...field, AXSubrole: "AXSecureTextField" })] }],
    [["press", "Show"], { bundles: { 42: "io.hebbian.ade" } }],
    [["fill", "Name", "hi"], { bundles: { 42: "com.apple.WebKit.WebContent" } }],
  ])("refuses unsafe or unsupported %j before any input", ([sub, ...payload], fixture) => {
    const result = run(["computer", sub, "--pid", "42", ...payload], { ...controls, ...fixture });
    expect(result).toMatchObject({ status: 1, stdout: "" });
    expect(result.stderr).toContain("computer_target_refused");
    expect(effects(result)).toEqual([]);
  });
});

describe("dure computer validation before OS effects", () => {
  it.each([
    ["computer"],
    ["computer", "help"],
    ["computer", "--help"],
    ["help", "computer"],
    ["computer", "type", "Notes", "hello", "--help"],
    ["computer", "key", "Notes", "-h"],
    ["computer", "activate", "--app", "Notes", "--help"],
    ["computer", "menu", "Notes", "File", "New Note", "--help"],
    ["computer", "screenshot", "--help"],
    ["computer", "state", "--help"],
    ["computer", "apps", "-h"],
    ["computer", "type", "--app", "Notes", "--text", "--help"],
    ["computer", "type", "--app", "Notes", "--foreground", "--help"],
  ])("help has no OS effects: %j", (...args) => {
    const result = run(args);
    expect(result).toMatchObject({ status: 0, stderr: "", calls: [] });
    expect(result.stdout).toContain("dure computer");
    expect(result.stdout).toContain("--text");
    expect(result.stdout).toContain("--key");
    expect(result.stdout).toContain("--foreground");
  });

  it.each([
    ["staet"],
    ["apps", "extra"],
    ["apps", "--app", "Notes"],
    ["apps", "--json"],
    ["state", "Notes", "extra"],
    ["activate", "Notes", "extra"],
    ["activate", "Notes", "--app", "Safari"],
    ["activate", "--app"],
    ["activate", "--app", ""],
    ["activate", "--app", "Notes", "--app", "Safari"],
    ["type", "Notes"],
    ["type", "Notes", "hello", "--dry-run"],
    ["type", "Notes", "--json", "hello"],
    ["type", "Notes", "--text"],
    ["type", "Notes", "--text", ""],
    ["type", "Notes", "hello", "--text", "world"],
    ["type", "Notes", "--text", "hello", "--text", "world"],
    ["type", "--app", "--text", "hello"],
    ["type", "Notes", "--key", "s"],
    ["key", "Notes"],
    ["key", "Notes", "cmd+s", "extra"],
    ["key", "Notes", "cmd+s", "--key", "cmd+q"],
    ["key", "Notes", "--key", "s", "--key", "q"],
    ["menu", "Notes", "File"],
    ["menu", "Notes", "File", "New Note", "extra"],
    ["screenshot", "first.png", "second.png"],
    ["screenshot", ""],
    ["screenshot", "--display"],
    ["screenshot", "--display", "0"],
    ["screenshot", "--display", "-1"],
    ["screenshot", "--display", "1.5"],
    ["screenshot", "--display", "main"],
    ["screenshot", "--display", "1", "--display", "2"],
    ["screenshot", "--display", "1", "--app", "Notes"],
    ["screenshot", "--app", ""],
    ["screenshot", "--app", "Notes", "first.png", "second.png"],
    ["screenshot", "--pid", "42"],
    ["window"],
    ["window", "Notes"],
    ["window", "--app", "Notes", "--display", "1"],
    ["window", "--app", "Notes", "one", "two"],
    ["tree"],
    ["tree", "Notes", "--full"],
    ["tree", "--app", "Notes", "--full", "--full"],
    ["tree", "--pid", "42", "--foreground"],
    ["press", "--pid", "42"],
    ["press", "--app", "Notes", "Show", "extra"],
    ["press", "--app", "Notes", "--foreground", "Show"],
    ["fill", "--app", "Notes", "Name"],
    ["fill", "--app", "Notes", "", "text"],
    ["fill", "--pid", "42", "--full", "Name", "text"],
    ["window", "--app", "Notes", "--full"],
    ["state", "--display", "1"],
    ["type", "--pid", "0", "hello"],
    ["type", "--pid", "1", "hello"],
    ["type", "--pid", "-1", "hello"],
    ["type", "--pid", "1.5", "hello"],
    ["type", "--pid", "1e3", "hello"],
    ["type", "--pid", "2147483648", "hello"],
    ["type", "--pid", "42", "--app", "Notes", "hello"],
    ["type", "--pid", "42", "--pid", "43", "hello"],
    ["type", "Notes", "--foreground", "--foreground", "hello"],
    ["key", "Notes", "--foreground=false", "return"],
    ["activate", "Notes", "--foreground"],
    ["state", "--foreground"],
    ["menu", "Notes", "File", "New Note", "--foreground"],
    ["activate", "--pid", "42", "Notes"],
    ["menu", "--pid", "42", "File", "New Note"],
  ])("rejects invalid arguments without OS effects: %j", (...args) => {
    const result = run(["computer", ...args]);
    expect(result).toMatchObject({ status: 1, stdout: "", calls: [] });
    expect(result.stderr.trim()).not.toBe("");
  });

  it.each([
    "cmdd+s", "cmd+F5", "F1", "pagedown", "hello", "cmd+", "cmd++s",
    "cmd++", "cmd+command+s", "ctrl+control+s", "constructor+s", "__proto__+s",
    "constructor", "__proto__", "", "\n", "\u0001", " ",
  ])("rejects unsupported or malformed key %j before activation", (key) => {
    const result = run(["computer", "key", "Notes", key]);
    expect(result).toMatchObject({ status: 1, stdout: "", calls: [] });
    expect(result.stderr).toMatch(/key|modifier/i);
  });
});

describe("dure computer macOS 27 per-app control and Automation prompt errors", () => {
  it.each([
    ["tree", ["tree", "--pid", "42"], {}],
    ["tree --full", ["tree", "--pid", "42", "--full"], {}],
    ["press", ["press", "--pid", "42", "Show"], {}],
    ["fill", ["fill", "--pid", "42", "Name", "after"], {}],
    ["type", ["type", "--pid", "42", "hello"], {}],
    ["type --no-pointer", ["type", "--pid", "42", "--no-pointer", "hello"], {}],
    ["key", ["key", "--pid", "42", "return"], {}],
    ["key --no-pointer", ["key", "--pid", "42", "--no-pointer", "return"], {}],
  ])("explains per-app -25211 refusal on macOS 27.3 for %s without acting", (_name, args, extra) => {
    const result = run(["computer", ...args], {
      ...controls,
      ...extra,
      trusted: true,
      axError: -25211,
      macosVersion: [27, 3, 0],
    });
    expect(result).toMatchObject({ status: 1, stdout: "" });
    expect(result.stderr).toContain("computer_permission_denied");
    expect(result.stderr).toContain("-25211");
    expect(result.stderr).toContain("macOS does not let Dure control this app yet");
    expect(result.stderr).toContain("Answer macOS's permission prompt if one is open");
    expect(result.stderr).toContain("System & App Protection Override");
    expect(result.stderr).not.toContain("no accessible window");
    expect(result.stderr).not.toContain("No unique control matched");
    expect(result.inputs.some(({ kind }) => ["press", "set", "posted"].includes(kind))).toBe(false);
  });

  it("preserves computer_permission_denied when AXPress or AXValue write itself returns -25211", () => {
    const pressed = run(["computer", "press", "--pid", "42", "Show"], {
      ...controls,
      pressError: -25211,
      macosVersion: [27, 3, 0],
    });
    expect(pressed).toMatchObject({ status: 1, stdout: "" });
    expect(pressed.stderr).toContain("computer_permission_denied");
    expect(pressed.stderr).toContain("System & App Protection Override");

    const filled = run(["computer", "fill", "--pid", "42", "Name", "after"], {
      ...controls,
      setError: -25211,
      macosVersion: [27, 3, 0],
    });
    expect(filled).toMatchObject({ status: 1, stdout: "" });
    expect(filled.stderr).toContain("computer_permission_denied");
    expect(filled.stderr).toContain("System & App Protection Override");
  });

  it("allows type and key when AXRole returns AXApplication (0)", () => {
    const typed = run(["computer", "type", "--pid", "42", "--no-pointer", "ok"], { appRole: "AXApplication" });
    expect(typed).toMatchObject({ status: 0, stderr: "" });
    expect(keystrokesOf(typed.inputs).map((k) => k.text).join("")).toBe("ok");
  });

  it("explains per-app -25211 refusal on macOS 27.3 for state and menu, including JXA errorNumber-only errors", () => {
    const state = run(["computer", "state"], {
      ...desktop({ accessibility: false }),
      trusted: true,
      macosVersion: [27, 3, 0],
    });
    expect(state).toMatchObject({ status: 1, stdout: "" });
    expect(state.stderr).toContain("computer_permission_denied");
    expect(state.stderr).toContain("macOS does not let Dure control this app yet (-25211)");
    expect(state.stderr).toContain("System & App Protection Override");

    // Localized macOS error without English "assistive access" text, code on errorNumber only.
    const menu = run(["computer", "menu", "Notes", "File", "New Note"], {
      trusted: true,
      menuError: { message: "보조 접근이 허용되지 않았습니다.", errorNumber: -25211 },
      macosVersion: [27, 3, 0],
    });
    expect(menu).toMatchObject({ status: 1, stdout: "" });
    expect(menu.stderr).toContain("computer_permission_denied");
    expect(menu.stderr).toContain("macOS does not let Dure control this app yet (-25211)");
    expect(menu.stderr).toContain("System & App Protection Override");
  });

  it.each([
    [[26, 5, 0], "Accessibility"],
    [[27, 0, 1], "Device Control and Data Access"],
    [[27, 3, 0], "System & App Protection Override"],
  ])("names the macOS %j privacy page when Dure is not trusted", (macosVersion, page) => {
    const tree = run(["computer", "tree", "--pid", "42"], { ...controls, trusted: false, macosVersion });
    expect(tree).toMatchObject({ status: 1, stdout: "" });
    expect(tree.stderr).toContain(`System Settings > Privacy & Security > ${page}`);

    const typed = run(["computer", "type", "--pid", "42", "--no-pointer", "hi"], { postAccess: false, macosVersion });
    expect(typed).toMatchObject({ status: 1, stdout: "" });
    expect(typed.stderr).toContain(`System Settings > Privacy & Security > ${page}`);
  });

  it("names Automation when System Events refuses tree --app or apps (-1743), including errorNumber-only errors", () => {
    for (const fixture of [
      { ...controls, resolveError: { message: "Apple 이벤트 전송이 승인되지 않았습니다.", errorNumber: -1743 } },
      { ...controls, automationStatuses: [-1743] },
    ]) {
      const result = run(["computer", "tree", "--app", "Notes"], {
        ...fixture,
        sessionBundle: "Library/Application Support/Dure/App Backups/Dure-0.3.96-test.app",
      });
      expect(result).toMatchObject({ status: 1, stdout: "" });
      expect(result.stderr).toContain("computer_permission_denied");
      expect(result.stderr).toContain("Automation permission is required");
      expect(result.stderr).toContain("System Settings > Privacy & Security > Automation");
      expect(result.stderr).toContain("retained backup");
    }

    const apps = run(["computer", "apps"], { automationStatuses: [-1743] });
    expect(apps).toMatchObject({ status: 1, stdout: "" });
    expect(apps.stderr).toContain("computer_permission_denied");
    expect(apps.stderr).toContain("Automation permission is required");
  });

  it("reports an open Automation prompt immediately for apps, state and tree --app instead of timing out", () => {
    const state = run(["computer", "state"], {
      ...desktop(),
      automationStatuses: [-600, -1744],
    });
    expect(state).toMatchObject({ status: 1, stdout: "" });
    expect(state.stderr).toContain("computer_permission_prompt_open");
    expect(state.stderr).toContain("macOS is asking whether Dure may control System Events (Automation)");
    expect(state.inputs).toContainEqual({ kind: "launch", bundleId: "com.apple.systemevents", options: 0x00010200 });
    expect(state.calls.some(({ detached }) => detached === true)).toBe(true);

    for (const args of [["apps"], ["tree", "--app", "Notes"]]) {
      const result = run(["computer", ...args], {
        ...controls,
        automationStatuses: [-1744],
      });
      expect(result).toMatchObject({ status: 1, stdout: "" });
      expect(result.stderr).toContain("computer_permission_prompt_open");
      expect(result.stderr).toContain("Answer macOS's prompt, then retry");
      expect(result.calls.some(({ detached }) => detached === true)).toBe(true);
    }
  });

  it("keeps window --pid working without System Events Automation permission", () => {
    for (const automationStatuses of [[-1743], [-1744]]) {
      const result = run(["computer", "window", "--pid", "42", "shot.png"], {
        ...desktop({ onScreen: [[42, ON_MAIN, { kCGWindowNumber: 14 }]] }),
        automationStatuses,
      });
      expect(result).toMatchObject({ status: 0, stderr: "", stdout: "shot.png\n" });
      expect(result.calls.some(({ detached }) => detached === true)).toBe(false);
    }
  });

  it("explains a possible macOS permission prompt on osascript ETIMEDOUT and keeps unknown-input warning for writes", () => {
    for (const args of [["apps"], ["state"], ["tree", "--pid", "42"]]) {
      const result = run(["computer", ...args], { timeout: true });
      expect(result).toMatchObject({ status: 1, stdout: "" });
      expect(result.stderr).toContain("computer_permission_prompt_open");
      expect(result.stderr).toContain("permission prompt may be open");
      expect(result.stderr).not.toContain("Input status is unknown");
      expect(result.stderr).not.toContain("ETIMEDOUT");
    }
    const writeTimeout = run(["computer", "type", "--pid", "42", "hi"], { timeout: true });
    expect(writeTimeout).toMatchObject({ status: 1, stdout: "" });
    expect(writeTimeout.stderr).toContain("computer_permission_prompt_open");
    expect(writeTimeout.stderr).toContain("Input status is unknown");
    expect(writeTimeout.stderr).toContain("inspect the app before retrying");
  });
});

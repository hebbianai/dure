import { describe, expect, it } from "vitest";
import { isDureAppBundle, performComputerInput } from "../cli/lib/computer-input.mjs";
import { runMacComputerInput } from "../cli/lib/macos-computer-input.mjs";
import {
  macosControlPermissionPage,
  parseMacosProductVersion,
  readMacosControlPermissionPage,
} from "../cli/lib/macos-computer-permissions.mjs";

const target = { pid: 42, generation: "process-one", bundle: "io.example.qa", ownerBundle: "io.example.qa", policy: 0 };
function desktop(overrides = {}) {
  let clock = 0;
  const calls = [];
  return {
    calls,
    resolve: () => [target],
    reserve: () => () => {},
    observe: () => ({ ...target, frontmostPid: 42 }),
    activate: (app) => { calls.push(["activate", app]); return true; },
    now: () => clock,
    wait: (ms) => { calls.push(["wait", ms]); clock += ms; },
    send: (request, app, beforePost) => { beforePost(); calls.push(["send", request]); },
    ...overrides,
  };
}
const input = { sub: "type", app: "QA", text: "hello 한글", foreground: true };

describe("computer input transaction", () => {
  it("rechecks the process after another agent releases the app", () => {
    let held = false;
    const adapter = desktop({
      reserve: () => { held = true; return () => { held = false; }; },
      observe: () => held ? { ...target, generation: "replaced" } : target,
    });
    expect(performComputerInput(input, adapter).error.code).toBe("computer_target_changed");
    expect(adapter.calls).toEqual([]);
    expect(held).toBe(false);
  });

  it("stops between characters if the person starts typing into this app", () => {
    let sent = 0;
    const adapter = desktop({
      observe: () => ({ ...target, frontmostPid: 42, keyboardIdleMs: sent ? 0 : 3000 }),
      send: (_request, _target, check) => { check(); sent++; check(); sent++; },
    });
    const result = performComputerInput({ ...input, foreground: false }, adapter);
    expect(result.error.code).toBe("computer_input_unconfirmed");
    expect(sent).toBe(1);
  });
  it.each(["io.hebbian.ade", "io.hebbian.ade.dev.a1b2c3", "io.hebbian.ade.release.d4e5"])(
    "sends nothing to Dure's own windows (%s), in either focus mode",
    (bundle) => {
      for (const request of [input, { ...input, foreground: false }, { sub: "activate", app: "Dure" }, { sub: "key", pid: 42, key: "return" },
        // The buttons of a card that asks the person, such as Trust on a folder's.
        { sub: "press", pid: 42, element: "Trust" }, { sub: "click", pid: 42, x: 1, y: 1 }]) {
        const adapter = desktop({
          resolve: () => [{ ...target, bundle }],
          observe: () => ({ ...target, bundle, frontmostPid: 42 }),
        });
        expect(performComputerInput(request, adapter)).toMatchObject({
          ok: false, error: { code: "computer_target_refused", inputMayHaveBeenSent: false },
        });
        expect(adapter.calls).toEqual([]);
      }
    },
  );

  it.each([
    // WebKit helpers are never an app to type into, whoever's they are.
    ["com.apple.WebKit.WebContent", "io.hebbian.ade", 2, "computer_target_refused"],
    ["com.apple.WebKit.WebContent", "com.apple.Safari", 2, "computer_target_refused"],
    // Not an app of its own, drawing for Dure.
    ["", "io.hebbian.ade.dev.abc", 2, "computer_target_refused"],
    ["com.apple.ViewBridgeAuxiliary", "io.hebbian.ade", 1, "computer_target_refused"],
    // An app a Dure terminal started, bundled or not.
    ["io.example.qa", "io.hebbian.ade", 0, null],
    ["", "io.hebbian.ade", 0, null],
    ["", "com.apple.Terminal", 2, null],
    ["io.example.qa", "com.apple.Terminal", 0, null],
    // Only a read answer counts.
    ["com.apple.Notes", null, 0, "computer_identity_unavailable"],
    ["com.apple.Notes", undefined, 0, "computer_identity_unavailable"],
    [undefined, "com.apple.Notes", 0, "computer_identity_unavailable"],
  ])("judges a %j process by the app responsible for it (%j, policy %j)", (bundle, ownerBundle, policy, code) => {
    const app = { ...target, bundle, ownerBundle, policy };
    const adapter = desktop({ resolve: () => [app], observe: () => ({ ...app, frontmostPid: 42 }) });
    const result = performComputerInput(input, adapter);
    if (code) {
      expect(result).toMatchObject({ ok: false, error: { code, inputMayHaveBeenSent: false } });
      expect(adapter.calls).toEqual([]);
    } else {
      expect(result).toMatchObject({ ok: true });
    }
  });

  it("judges the process again on every observation, as one that became Dure", () => {
    let observed = 0;
    const adapter = desktop({ observe: () => ({ ...target, frontmostPid: 42, bundle: ++observed > 1 ? "io.hebbian.ade" : target.bundle }) });
    expect(performComputerInput(input, adapter)).toMatchObject({
      ok: false, error: { code: "computer_target_refused", inputMayHaveBeenSent: false },
    });
    expect(adapter.calls.some(([kind]) => kind === "send")).toBe(false);
  });

  it("tells a Dure app's bundle from another app's", () => {
    expect(isDureAppBundle("io.hebbian.ade")).toBe(true);
    expect(isDureAppBundle("io.hebbian.ade.dev.abc")).toBe(true);
    for (const other of ["io.hebbian.adelaide", "com.apple.Notes", "", null, undefined]) {
      expect(isDureAppBundle(other)).toBe(false);
    }
    const adapter = desktop({ resolve: () => [{ ...target, bundle: "io.hebbian.adelaide" }] });
    expect(performComputerInput(input, adapter)).toMatchObject({ ok: true });
  });

  it("sends to the pinned background process without activation or focus waiting", () => {
    const request = { sub: "type", pid: 42, text: "hello 한글" };
    const adapter = desktop({ observe: () => ({ ...target, frontmostPid: 7 }) });
    expect(performComputerInput(request, adapter)).toMatchObject({ ok: true, focusMode: "background" });
    expect(adapter.calls).toEqual([["send", request]]);
    expect(adapter.now()).toBe(0);
  });

  it("allows the user to switch other apps during background delivery", () => {
    let observations = 0;
    const request = { sub: "key", pid: 42, key: "return" };
    const adapter = desktop({ observe: () => ({ ...target, frontmostPid: ++observations % 2 ? 7 : 8 }) });
    expect(performComputerInput(request, adapter)).toMatchObject({ ok: true, focusMode: "background" });
    expect(adapter.calls).toEqual([["send", request]]);
  });

  it("never falls back to activation when background input fails", () => {
    const adapter = desktop({ send: (_request, _target, beforePost) => {
      beforePost(); throw new Error("background dispatch unavailable");
    } });
    expect(performComputerInput({ ...input, foreground: false }, adapter)).toMatchObject({
      ok: false, error: { code: "computer_input_unconfirmed", inputMayHaveBeenSent: true },
    });
    expect(adapter.calls).toEqual([]);
  });

  it("keeps generation checks between background input events", () => {
    let generation = target.generation;
    const adapter = desktop({
      observe: () => ({ ...target, generation, frontmostPid: 7 }),
      send: (_request, _target, beforePost) => {
        beforePost(); generation = "replacement"; beforePost();
        throw new Error("must not send to replacement");
      },
    });
    expect(performComputerInput({ ...input, foreground: false }, adapter)).toMatchObject({
      ok: false, error: { code: "computer_input_unconfirmed", inputMayHaveBeenSent: true },
    });
    expect(adapter.calls).toEqual([]);
  });
  it("pins one process and checks it before activation, before and after input", () => {
    const observations = [];
    const adapter = desktop({ observe: (pid) => {
      observations.push(pid);
      return { ...target, frontmostPid: 42 };
    } });
    expect(performComputerInput(input, adapter)).toEqual({ ok: true, pid: 42, action: "type", inputAttempted: true, focusMode: "foreground" });
    expect(adapter.calls).toEqual([["activate", target], ["send", input]]);
    expect(observations).toEqual([42, 42, 42, 42, 42]);
  });

  it.each([
    [[], "computer_app_not_running"],
    [[target, { pid: 43, generation: "process-two" }], "computer_app_ambiguous"],
    [[{ pid: 42 }], "computer_identity_unavailable"],
  ])("refuses unavailable or ambiguous targets", (candidates, code) => {
    const adapter = desktop({ resolve: () => candidates });
    expect(performComputerInput(input, adapter)).toMatchObject({ ok: false, error: { code, inputMayHaveBeenSent: false } });
    expect(adapter.calls).toEqual([]);
  });

  it("waits for delayed activation rather than guessing from elapsed time", () => {
    const adapter = desktop();
    adapter.observe = () => ({ ...target, frontmostPid: adapter.now() >= 650 ? 42 : 7 });
    expect(performComputerInput(input, adapter).ok).toBe(true);
    expect(adapter.now()).toBe(650);
    expect(adapter.calls.filter(([action]) => action === "send")).toHaveLength(1);
  });

  it("bounds activation waiting and never sends to another app", () => {
    const adapter = desktop({ observe: () => ({ ...target, frontmostPid: 7 }) });
    expect(performComputerInput(input, adapter)).toMatchObject({ ok: false, error: { code: "computer_activation_timeout", inputMayHaveBeenSent: false } });
    expect(adapter.now()).toBe(5000);
    expect(adapter.calls.some(([action]) => action === "send")).toBe(false);
  });

  it("does not retry a refused activation", () => {
    let activations = 0;
    const adapter = desktop({ activate: () => { activations++; return false; } });
    expect(performComputerInput(input, adapter).error.code).toBe("computer_activation_failed");
    expect(activations).toBe(1);
    expect(adapter.calls).toEqual([]);
  });

  it.each([null, { ...target, generation: "reused-pid" }, { ...target, pid: 43 }])(
    "rejects exit or replacement after selecting the process", (observation) => {
      const adapter = desktop({ observe: () => observation });
      expect(performComputerInput(input, adapter).error.code).toBe("computer_target_changed");
      expect(adapter.calls).toEqual([]);
    },
  );

  it.each([null, { ...target, generation: "new-process", frontmostPid: 42 }, { ...target, frontmostPid: 7 }])(
    "checks the target again immediately before sending", (changed) => {
      let observations = 0;
      const adapter = desktop({ observe: () => ++observations < 3 ? { ...target, frontmostPid: 42 } : changed });
      const outcome = performComputerInput(input, adapter);
      expect(outcome).toMatchObject({ ok: false, error: { inputMayHaveBeenSent: false } });
      expect(adapter.calls.some(([action]) => action === "send")).toBe(false);
    },
  );

  it.each([null, { ...target, frontmostPid: 7 }])("reports uncertain delivery after input, without retrying", (changed) => {
    let observations = 0;
    const adapter = desktop({ observe: () => ++observations < 5 ? { ...target, frontmostPid: 42 } : changed });
    expect(performComputerInput(input, adapter)).toMatchObject({ ok: false, error: { code: "computer_input_unconfirmed", inputMayHaveBeenSent: true } });
    expect(adapter.calls.filter(([action]) => action === "send")).toHaveLength(1);
  });

  it("does not claim no input when native dispatch raises", () => {
    const adapter = desktop({ send: (request, app, beforePost) => { beforePost(); throw new Error("dispatch failed"); } });
    expect(performComputerInput(input, adapter)).toMatchObject({ ok: false, error: { code: "computer_input_unconfirmed", inputMayHaveBeenSent: true } });
  });

  it("reports no input if preparation fails before posting an event", () => {
    const adapter = desktop({ send: () => { throw new Error("permission denied"); } });
    expect(performComputerInput(input, adapter)).toMatchObject({ ok: false, error: { inputMayHaveBeenSent: false } });
  });

  it("checks activate without dispatching a key", () => {
    const adapter = desktop();
    expect(performComputerInput({ sub: "activate", pid: 42 }, adapter)).toMatchObject({ ok: true, inputAttempted: false });
    expect(adapter.calls).toEqual([["activate", target]]);
  });
});

describe("macOS input receipt", () => {
  it.each([
    { status: null, error: { code: "ETIMEDOUT" } },
    { status: 0, stdout: "not-json" },
    { status: 0, stdout: '{"ok":true,"pid":0,"action":"type"}' },
    { status: 0, stdout: '{"ok":true,"pid":42,"action":"activate"}' },
    { status: 0, stdout: '{"ok":true,"pid":42,"action":"type","focusMode":"background"}' },
    { status: 0, stdout: '{"ok":false,"error":{"code":"computer_focus_changed","message":"Focus changed"}}' },
  ])("never converts a failure or uncertain response into success", (result) => {
    expect(() => runMacComputerInput(input, { platform: "darwin", run: () => result })).toThrow();
  });

  it("does not launch osascript on unsupported platforms", () => {
    expect(() => runMacComputerInput(input, { platform: "linux", run: () => { throw new Error("called OS"); } })).toThrow("computer_unsupported_platform");
  });

  it("rejects a successful receipt for a different PID", () => {
    expect(() => runMacComputerInput({ ...input, pid: 42 }, { platform: "darwin", run: () => ({
      status: 0, stdout: '{"ok":true,"pid":43,"action":"type"}',
    }) })).toThrow("computer_invalid_receipt");
  });

  it("explains a possible macOS permission prompt instead of raw ETIMEDOUT while keeping input-status warning for writes", () => {
    expect(() => runMacComputerInput(input, { platform: "darwin", run: () => ({
      status: null, error: { code: "ETIMEDOUT" },
    }) })).toThrow(/computer_permission_prompt_open.*Input status is unknown/);
    expect(() => runMacComputerInput({ sub: "tree", pid: 42, full: false }, { platform: "darwin", run: () => ({
      status: null, error: { code: "ETIMEDOUT" },
    }) })).toThrow(/computer_permission_prompt_open.*then retry\./);
  });

  it("preserves computer_permission_denied only when the action itself was refused, not on post-action reads", () => {
    const refusedAction = desktop({
      send: (_request, _target, beforePost) => {
        beforePost();
        const error = new Error("macOS does not let Dure control this app yet (-25211).");
        error.code = "computer_permission_denied";
        error.actionNotExecuted = true;
        throw error;
      },
    });
    expect(performComputerInput(input, refusedAction)).toMatchObject({
      ok: false,
      error: { code: "computer_permission_denied", inputMayHaveBeenSent: false },
    });

    const postActionRead = desktop({
      send: (_request, _target, beforePost) => {
        beforePost();
        const error = new Error("macOS does not let Dure control this app yet (-25211).");
        error.code = "computer_permission_denied";
        throw error;
      },
    });
    expect(performComputerInput(input, postActionRead)).toMatchObject({
      ok: false,
      error: { code: "computer_input_unconfirmed", inputMayHaveBeenSent: true },
    });
  });
});

describe("macOS desktop-control permission page naming", () => {
  it.each([
    ["15.4.1", "Accessibility"],
    ["26.5", "Accessibility"],
    ["27.0", "Device Control and Data Access"],
    ["27.0.1", "Device Control and Data Access"],
    ["27.2.4", "Device Control and Data Access"],
    ["27.3", "System & App Protection Override"],
    ["27.3.1", "System & App Protection Override"],
    ["28.0.0", "System & App Protection Override"],
  ])("maps macOS %s to %s", (version, expected) => {
    const parsed = parseMacosProductVersion(version);
    expect(macosControlPermissionPage(parsed?.major, parsed?.minor)).toBe(expected);
  });

  it("reads ProductVersion from SystemVersion.plist on macOS and falls back safely", () => {
    const plist = "<dict><key>ProductVersion</key><string>27.3.0</string></dict>";
    expect(readMacosControlPermissionPage({ platform: "darwin", readFile: () => plist })).toBe(
      "System & App Protection Override",
    );
    expect(readMacosControlPermissionPage({ platform: "linux", readFile: () => plist })).toBe("Accessibility");
    expect(readMacosControlPermissionPage({ platform: "darwin", readFile: () => { throw new Error("missing"); } })).toBe(
      "Accessibility",
    );
  });
});

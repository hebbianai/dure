import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { writeRegistry } from "./lib/dure-session-test-fixture.mjs";

const cli = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
/** The keys hmux guards, shared with hmux-cli's NamedKey tests (#2201). */
const OPTION_KEYS = JSON.parse(
  readFileSync(new URL("../hmux/crates/hmux-cli/testdata/option-keys-v1.json", import.meta.url), "utf8"),
).keys;
const roots = [];
afterEach(() => { for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true }); });

const KEY_CAPABILITIES = ["semantic_key_input_v1", "draft_guarded_key_input_v1", "draft_guarded_option_key_input_v1"];

function fixture({ source = "local", fence = true, capabilities = KEY_CAPABILITIES, response, failure = false, otherAgents = [] } = {}) {
  const root = mkdtempSync(join(tmpdir(), "dure-send-keys-"));
  roots.push(root);
  const hmux = join(root, "hmux");
  const calls = join(root, "calls.jsonl");
  writeFileSync(calls, "");
  const binding = { runtime: "hmux_managed_v1", source, hostId: "local", sessionId: "session-1", workspaceId: "workspace-1",
    ...(fence ? { stopFence: { runnerPrincipal: "runner", runnerInstance: "instance", channelEpoch: "18446744073709551615", hostInstanceId: "host", terminalEpoch: "epoch-1" } } : {}) };
  writeRegistry(root, [{ id: "agent-1", name: "worker", project: "fixture", sessionId: "session-1", runtimeBinding: binding },
    ...otherAgents.map((id) => ({ id, name: "worker", project: "fixture", sessionId: `session-${id}`, runtimeBinding: binding }))]);
  const receipt = response ?? { schemaVersion: 1, ok: true, sessionId: "session-1", workspaceId: "workspace-1",
    receipt: { terminalEpoch: "epoch-1", keys: ["11", "12", "13"].map((recordId) => ({ recordId, state: "written_to_pty" })) } };
  writeFileSync(hmux, `#!${process.execPath}
import { appendFileSync } from 'node:fs';
const args = process.argv.slice(2);
appendFileSync(${JSON.stringify(calls)}, JSON.stringify(args) + '\\n');
if (args.includes('capabilities')) {
  console.log(JSON.stringify({ schemaVersion: 1, capabilities: ${JSON.stringify(capabilities)} }));
} else {
  console.log(${JSON.stringify(JSON.stringify(receipt))});
  process.exitCode = ${failure ? 1 : 0};
}
`, { mode: 0o700 });
  return {
    run: (args) => spawnSync(process.execPath, [cli, "send-keys", ...args], {
      env: { PATH: process.env.PATH, HOME: root, DURE_HOME: root, DURE_APP_CHANNEL: "stable", DURE_HMUX_BIN: hmux,
        HMUX_DISCOVERY_ROOT: join(root, "discovery") }, encoding: "utf8", timeout: 10_000,
    }),
    calls: () => readFileSync(calls, "utf8").trim().split("\n").filter(Boolean).map(JSON.parse),
  };
}

describe("dure send-keys", () => {
  it("prints help without contacting a runtime", () => {
    const f = fixture();
    const result = f.run(["--help"]);
    expect(result.status).toBe(0);
    expect(result.stdout).toContain("dure send-keys worker C-c");
    expect(f.calls()).toEqual([]);
  });

  it("directs a person to the selected backend without writing keys to a local namesake", () => {
    const f = fixture();
    const result = f.run(["agent-1", "Enter", "--backend", "server", "--ignore-draft", "--json"]);
    expect(result.status).toBe(1);
    expect(JSON.parse(result.stdout).error).toMatchObject({ deliveryState: "not_written",
      message: expect.stringContaining("dure tui --backend server") });
    expect(f.calls()).toEqual([]);
  });

  it("sends ordered semantic keys once to an exact fenced target and emits receipts", () => {
    const f = fixture();
    const result = f.run(["agent-1", "C-c", "Up", "Right", "--json"]);
    expect(result.status, result.stderr).toBe(0);
    const commands = f.calls().filter((args) => args.includes("command-input"));
    expect(commands).toHaveLength(1);
    expect(commands[0]).not.toContain("--draft-guard-wait-ms");
    expect(commands[0].slice(-6)).toEqual(["--key", "C-c", "--key", "Up", "--key", "Right"]);
    const fence = JSON.parse(commands[0][commands[0].indexOf("--expected-fence-json") + 1]);
    expect(fence).toMatchObject({ session_id: "session-1", workspace_id: "workspace-1", channel_epoch: "18446744073709551615", terminal_epoch: "epoch-1" });
    expect(JSON.parse(result.stdout)).toMatchObject({ apiVersion: "dure.send-keys/v1", ok: true,
      target: { agentId: "agent-1", sessionId: "session-1", workspaceId: "workspace-1" },
      receipt: { keys: [{ recordId: "11" }, { recordId: "12" }, { recordId: "13" }] } });
  });

  it("sends nothing by name where the backend can't say whether another Agent is named that", () => {
    const f = fixture();
    const result = f.run(["worker", "C-c", "--json"]);
    expect(result.status).toBe(1);
    expect(JSON.parse(result.stdout)).toMatchObject({ ok: false, error: { code: "target_not_unique", deliveryState: "not_written",
      message: "Couldn't check this computer for another Agent named \"worker\". To be sure, use its ID: dure send-keys agent-1 C-c" } });
    expect(f.calls()).toEqual([]);
  });

  it.each([{ source: "ssh" }, { fence: false }, { capabilities: [] }])("refuses unavailable authority or capability without input: %j", (options) => {
    const f = fixture(options);
    const result = f.run(["agent-1", "C-c", "--json"]);
    expect(result.status).not.toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({ ok: false, error: { deliveryState: "not_written" } });
    expect(f.calls().filter((args) => args.includes("command-input"))).toEqual([]);
  });

  // project/name is the same for both, so it cannot select either (#2454).
  it("refuses a name two Agents of one project share, names each by Agent ID, and invokes no Hmux", () => {
    const f = fixture({ otherAgents: ["agent-twin"] });
    const result = f.run(["fixture/worker", "Enter", "--json"]);
    expect(result.status).toBe(1);
    expect(JSON.parse(result.stdout)).toMatchObject({ ok: false, error: { code: "target_not_unique", deliveryState: "not_written",
      message: "2 Agents match fixture/worker. Retry with one of them:\n" +
        "  worker\tfixture\tunavailable\n    dure send-keys agent-1 Enter\n" +
        "  worker\tfixture\tunavailable\n    dure send-keys agent-twin Enter\nNo Agent was selected." } });
    expect(f.calls()).toEqual([]);
  });

  it.each([[], ["worker"], ["worker", "Enter", "--typo"], ["worker", ...Array(65).fill("Enter")],
    ["worker", "Enter", "--draft-wait", "61"], ["worker", "Enter", "--draft-wait", "1", "--ignore-draft"]]
    .map((args) => ({ args })))("rejects invalid command arguments before invoking Hmux: %j", ({ args }) => {
    const f = fixture();
    const result = f.run([...args, "--json"]);
    expect(result.status).not.toBe(0);
    expect(JSON.parse(result.stdout).ok).toBe(false);
    expect(f.calls()).toEqual([]);
  });

  it("preserves a partial failure receipt without retrying input", () => {
    const f = fixture({ failure: true, response: { schemaVersion: 1, ok: false,
      error: { code: "hmux_terminal_input_outcome_unknown", message: "Receipt deadline elapsed", deliveryState: "outcome_unknown", keyIndex: 1 },
      receipt: { terminalEpoch: "epoch-1", keys: [{ recordId: "11", state: "written_to_pty" }] } } });
    const result = f.run(["agent-1", "C-c", "Escape", "--json"]);
    expect(result.status).not.toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({ ok: false, error: { deliveryState: "outcome_unknown", keyIndex: 1 },
      receipt: { keys: [{ recordId: "11" }] } });
    expect(f.calls().filter((args) => args.includes("command-input"))).toHaveLength(1);
  });

  it.each([
    { terminalEpoch: "wrong", keys: [{ recordId: "11", state: "written_to_pty" }] },
    { terminalEpoch: "epoch-1", keys: [{ recordId: "11", state: "accepted" }] },
    { terminalEpoch: "epoch-1", keys: [] },
  ])("does not claim delivery from an invalid final receipt: %j", (receipt) => {
    const f = fixture({ response: { schemaVersion: 1, ok: true, sessionId: "session-1", workspaceId: "workspace-1", receipt } });
    const result = f.run(["agent-1", "Escape", "--json"]);
    expect(result.status).not.toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({ ok: false, error: { deliveryState: "outcome_unknown" } });
    expect(f.calls().filter((args) => args.includes("command-input"))).toHaveLength(1);
  });

  it("does not accept receipts from a different target or noncontiguous records", () => {
    for (const patch of [
      { sessionId: "replacement" }, { workspaceId: "wrong-workspace" },
      { receipt: { terminalEpoch: "epoch-1", keys: ["11", "13", "14"].map((recordId) => ({ recordId, state: "written_to_pty" })) } },
    ]) {
      const f = fixture({ response: { schemaVersion: 1, ok: true, sessionId: "session-1", workspaceId: "workspace-1",
        receipt: { terminalEpoch: "epoch-1", keys: ["11", "12", "13"].map((recordId) => ({ recordId, state: "written_to_pty" })) }, ...patch } });
      const result = f.run(["agent-1", "C-c", "Up", "Right", "--json"]);
      expect(result.status).not.toBe(0);
      expect(JSON.parse(result.stdout).error.deliveryState).toBe("outcome_unknown");
      expect(f.calls().filter((args) => args.includes("command-input"))).toHaveLength(1);
    }
  });

  describe("a batch with Enter or a digit", () => {
    const keyReceipt = (ids, extra = { draftGuarded: true }) => ({ schemaVersion: 1, ok: true, sessionId: "session-1",
      workspaceId: "workspace-1", receipt: { terminalEpoch: "epoch-1",
        keys: ids.map((recordId) => ({ recordId, state: "written_to_pty" })), ...extra } });
    const refused = (error, written = []) => ({ failure: true, response: { schemaVersion: 1, ok: false, error,
      receipt: { terminalEpoch: "epoch-1", keys: written.map((recordId) => ({ recordId, state: "written_to_pty" })),
        draftGuarded: true } } });
    const guardFlag = (f) => {
      const command = f.calls().find((args) => args.includes("command-input"));
      const index = command.indexOf("--draft-guard-wait-ms");
      return index < 0 ? null : command[index + 1];
    };

    it.each([
      [["Down", "Enter"], "30000", ["21", "21"], true],
      [["y", "Enter", "n", "Enter"], "30000", ["21", "21", "22", "22"], false],
      [["Up", "Up", "Enter", "--draft-wait", "5"], "5000", ["21", "21", "21"], true],
      [["Shift+Enter"], "30000", ["21"], true],
      [["C-m"], "30000", ["21"], true],
      [["Ctrl+Shift+j"], "30000", ["21"], true],
      [["Down", "Enter", "--ignore-draft"], null, ["21", "22"], false],
      [["Down", "C-c", "--draft-wait", "5"], null, ["21", "22"], false],
      // A digit picks a dialog's option without Enter (#2201).
      [["1"], "30000", ["21"], true],
      [["Shift+3", "--draft-wait", "5"], "5000", ["21"], true],
      [["Down", "2", "Up"], "30000", ["21", "21", "22"], false],
      [["y", "Enter", "1"], "30000", ["21", "21", "22"], false],
      [["1", "--ignore-draft"], null, ["21"], false],
    ])("asks Hmux to guard %j with a %s ms wait, keys in order", (args, wait, ids, atomic) => {
      const flag = args.findIndex((arg) => arg.startsWith("--"));
      const keys = flag < 0 ? args : args.slice(0, flag);
      const f = fixture({ response: keyReceipt(ids, wait ? { draftGuarded: true, ...(atomic ? { atomic } : {}) } : {}) });
      const result = f.run(["agent-1", ...args, "--json"]);
      expect(result.status, result.stderr).toBe(0);
      expect(guardFlag(f)).toBe(wait);
      const command = f.calls().find((call) => call.includes("command-input"));
      expect(command.slice(-2 * keys.length)).toEqual(keys.flatMap((key) => ["--key", key]));
    });

    it("reports one draft-guarded write for keys and their Enter", () => {
      const f = fixture({ response: keyReceipt(["21", "21"], { draftGuarded: true, atomic: true }) });
      const result = f.run(["agent-1", "Down", "Enter"]);
      expect(result.status, result.stderr).toBe(0);
      expect(result.stdout).toBe("Sent 2 key(s) · written_to_pty (one draft-guarded write)\n");
      expect(result.stderr).toBe("");
    });

    it("reports a guarded batch of several writes, including one after a refused attempt", () => {
      const f = fixture({ response: keyReceipt(["21", "21", "23", "23", "24"]) });
      const result = f.run(["agent-1", "y", "Enter", "n", "Enter", "Down"]);
      expect(result.status, result.stderr).toBe(0);
      expect(result.stdout).toBe("Sent 5 key(s) · written_to_pty (draft-guarded)\n");
    });

    it("refuses Escape before Enter with the two commands that send it on its own", () => {
      const f = fixture(refused({ code: "hmux_key_input_escape_before_submit", keyIndex: 0,
        message: "Key 0 encodes a lone ESC", keyDeliveryState: "not_written", deliveryState: "not_written" }));
      const result = f.run(["agent-1", "Escape", "Up", "Enter", "--json"]);
      expect(result.status).toBe(1);
      const report = JSON.parse(result.stdout);
      expect(report.error).toMatchObject({ code: "invalid_arguments", deliveryState: "not_written" });
      expect(report.error.message).toContain("'dure send-keys agent-1 Escape', then 'dure send-keys agent-1 Up Enter'");
    });

    it("names the keys already written when a later Enter is refused, and what is left to send", () => {
      const f = fixture(refused({ code: "hmux_input_draft_pending", keyIndex: 2, keyDeliveryState: "not_written",
        deliveryState: "partial", message: "Nothing from keyIndex 2 on was written: the target terminal is waiting for its user. The 2 key(s) before keyIndex 2 were written; send only the keys from keyIndex 2 on again." },
      ["21", "21"]));
      const result = f.run(["agent-1", "y", "Enter", "n", "Enter", "--draft-wait", "1", "--json"]);
      expect(result.status).toBe(1);
      const report = JSON.parse(result.stdout);
      expect(report.error).toMatchObject({ code: "hmux_input_draft_pending", keyIndex: 2, deliveryState: "partial" });
      expect(report.error.message).toContain("Written: y Enter. Once it clears, send only n Enter");
      expect(report.receipt.keys).toHaveLength(2);
      expect(f.calls().filter((args) => args.includes("command-input"))).toHaveLength(1);
    });

    it("fails with nothing written while the terminal is the person's, and says how to proceed", () => {
      const f = fixture(refused({ code: "hmux_input_draft_pending", keyIndex: 0, keyDeliveryState: "not_written",
        deliveryState: "not_written", message: "Nothing was written: the target terminal is waiting for its user." }));
      const result = f.run(["agent-1", "Down", "Enter", "--draft-wait", "1"]);
      expect(result.status).toBe(1);
      expect(result.stderr).toContain("hmux_input_draft_pending");
      expect(result.stderr).toContain("Retry later");
      expect(result.stderr).toContain("--ignore-draft writes the keys anyway");
      expect(result.stderr).toContain("(not_written)");
    });

    it("warns when a session's Host predates guarded keys and wrote them as typed", () => {
      const f = fixture({ response: keyReceipt(["11", "12"], { draftGuarded: false }) });
      const result = f.run(["agent-1", "Down", "Enter"]);
      expect(result.status, result.stderr).toBe(0);
      expect(result.stderr).toContain("predates draft-guarded keys. Restart that session");
    });

    it("writes keys as typed with a warning when the selected hmux cannot guard them", () => {
      const f = fixture({ capabilities: ["semantic_key_input_v1"] });
      const result = f.run(["agent-1", "C-c", "Up", "Enter"]);
      expect(result.status, result.stderr).toBe(0);
      expect(guardFlag(f)).toBe(null);
      expect(result.stderr).toContain("the selected hmux predates draft-guarded keys. Update Hmux");
    });

    it("asks an hmux that guards only submits to guard digits before the last Enter", () => {
      const f = fixture({ capabilities: KEY_CAPABILITIES.slice(0, 2), response: keyReceipt(["21", "21"], { draftGuarded: true, atomic: true }) });
      const result = f.run(["agent-1", "3", "Enter"]);
      expect(result.status, result.stderr).toBe(0);
      expect(guardFlag(f)).toBe("30000");
      expect(result.stderr).toBe("");
    });

    it.each(OPTION_KEYS)("asks for the guard on the keys hmux guards: $key", ({ key, submits, choosesOption }) => {
      for (const [capabilities, guarded] of [[KEY_CAPABILITIES, choosesOption], [KEY_CAPABILITIES.slice(0, 2), submits]]) {
        const f = fixture({ capabilities, response: keyReceipt(["21"], guarded ? { draftGuarded: true, atomic: true } : {}) });
        const result = f.run(["agent-1", key, "--json"]);
        expect(result.status, result.stderr).toBe(0);
        expect(guardFlag(f)).toBe(guarded ? "30000" : null);
      }
    });

    it("keeps an older hmux's guard on Enter and names the digit after it that went as typed", () => {
      const f = fixture({ capabilities: KEY_CAPABILITIES.slice(0, 2), response: keyReceipt(["21", "21", "22", "23"]) });
      const result = f.run(["agent-1", "y", "Enter", "Down", "1", "--json"]);
      expect(result.status, result.stderr).toBe(0);
      expect(guardFlag(f)).toBe("30000");
      expect(JSON.parse(result.stdout).receipt).toMatchObject({ draftGuarded: true, unguardedKeyIndex: 3 });
      expect(result.stderr).toContain("the selected hmux predates draft-guarded digits, so the digit at keyIndex 3 was written as typed. Update Hmux");
    });

    it("writes a lone digit as typed with a warning when the selected hmux cannot guard it", () => {
      const f = fixture({ capabilities: KEY_CAPABILITIES.slice(0, 2), response: keyReceipt(["21"], {}) });
      const result = f.run(["agent-1", "1"]);
      expect(result.status, result.stderr).toBe(0);
      expect(guardFlag(f)).toBe(null);
      expect(result.stderr).toContain("the selected hmux predates draft-guarded digits");
    });

    it("warns when a session's Host guarded the Enter but not the digit after it", () => {
      const f = fixture({ response: keyReceipt(["21", "22"], { draftGuarded: true, unguardedKeyIndex: 1 }) });
      const result = f.run(["agent-1", "Enter", "1", "--json"]);
      expect(result.status, result.stderr).toBe(0);
      expect(guardFlag(f)).toBe("30000");
      expect(JSON.parse(result.stdout).receipt.unguardedKeyIndex).toBe(1);
      expect(result.stderr).toContain("its Hmux runtime predates draft-guarded digits, so the digit at keyIndex 1 was written as typed. Restart that session");
    });

    it.each([
      { draftGuarded: true, unguardedKeyIndex: 2 },
      { draftGuarded: true, unguardedKeyIndex: "1" },
      { draftGuarded: false, unguardedKeyIndex: 1 },
    ])("does not claim delivery from a receipt that names an impossible unguarded digit: %j", (extra) => {
      const f = fixture({ response: keyReceipt(["21", "22"], extra) });
      const result = f.run(["agent-1", "Enter", "1", "--json"]);
      expect(result.status).not.toBe(0);
      expect(JSON.parse(result.stdout).error.deliveryState).toBe("outcome_unknown");
    });

    it.each([
      { keys: ["21", "22"], atomic: true, draftGuarded: true },
      { keys: ["21", "21"], draftGuarded: true },
      { keys: ["22", "21"], draftGuarded: true },
      { keys: ["21", "21"] },
    ])("does not claim delivery from an inconsistent guarded receipt: %j", ({ keys, ...rest }) => {
      const f = fixture({ response: { schemaVersion: 1, ok: true, sessionId: "session-1", workspaceId: "workspace-1",
        receipt: { terminalEpoch: "epoch-1", keys: keys.map((recordId) => ({ recordId, state: "written_to_pty" })), ...rest } } });
      const result = f.run(["agent-1", "Down", "Enter", "--json"]);
      expect(result.status).not.toBe(0);
      expect(JSON.parse(result.stdout).error.deliveryState).toBe("outcome_unknown");
    });

    it("does not accept a guarded receipt for a batch it did not guard", () => {
      const f = fixture({ response: keyReceipt(["21", "21"], { draftGuarded: true, atomic: true }) });
      const result = f.run(["agent-1", "Down", "Up", "--json"]);
      expect(result.status).not.toBe(0);
      expect(JSON.parse(result.stdout).error.deliveryState).toBe("outcome_unknown");
    });
  });
});

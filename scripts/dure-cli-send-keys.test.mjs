import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { writeRegistry } from "./lib/dure-session-test-fixture.mjs";

const cli = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
const roots = [];
afterEach(() => { for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true }); });

const KEY_CAPABILITIES = ["semantic_key_input_v1", "draft_guarded_key_input_v1"];

function fixture({ source = "local", fence = true, capabilities = KEY_CAPABILITIES, response, failure = false } = {}) {
  const root = mkdtempSync(join(tmpdir(), "dure-send-keys-"));
  roots.push(root);
  const hmux = join(root, "hmux");
  const calls = join(root, "calls.jsonl");
  writeFileSync(calls, "");
  const binding = { runtime: "hmux_managed_v1", source, hostId: "local", sessionId: "session-1", workspaceId: "workspace-1",
    ...(fence ? { stopFence: { runnerPrincipal: "runner", runnerInstance: "instance", channelEpoch: "18446744073709551615", hostInstanceId: "host", terminalEpoch: "epoch-1" } } : {}) };
  writeRegistry(root, [{ id: "agent-1", name: "worker", project: "fixture", sessionId: "session-1", runtimeBinding: binding }]);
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

  it("sends ordered semantic keys once to an exact fenced target and emits receipts", () => {
    const f = fixture();
    const result = f.run(["worker", "C-c", "Up", "Right", "--json"]);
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

  it.each([{ source: "ssh" }, { fence: false }, { capabilities: [] }])("refuses unavailable authority or capability without input: %j", (options) => {
    const f = fixture(options);
    const result = f.run(["worker", "C-c", "--json"]);
    expect(result.status).not.toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({ ok: false, error: { deliveryState: "not_written" } });
    expect(f.calls().filter((args) => args.includes("command-input"))).toEqual([]);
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
    const result = f.run(["worker", "C-c", "Escape", "--json"]);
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
    const result = f.run(["worker", "Escape", "--json"]);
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
      const result = f.run(["worker", "C-c", "Up", "Right", "--json"]);
      expect(result.status).not.toBe(0);
      expect(JSON.parse(result.stdout).error.deliveryState).toBe("outcome_unknown");
      expect(f.calls().filter((args) => args.includes("command-input"))).toHaveLength(1);
    }
  });

  describe("a batch that submits", () => {
    const guardedReceipt = (keys = 2) => ({ schemaVersion: 1, ok: true, sessionId: "session-1", workspaceId: "workspace-1",
      receipt: { terminalEpoch: "epoch-1", keys: Array(keys).fill({ recordId: "21", state: "written_to_pty" }),
        atomic: true, draftGuarded: true } });
    const guardFlag = (f) => {
      const command = f.calls().find((args) => args.includes("command-input"));
      const index = command.indexOf("--draft-guard-wait-ms");
      return index < 0 ? null : command[index + 1];
    };

    it.each([
      [["Down", "Enter"], "30000"],
      [["Down", "Enter", "--draft-wait", "5"], "5000"],
      [["Shift+Enter"], "30000"],
      [["C-m"], "30000"],
      [["Ctrl+Shift+j"], "30000"],
      [["Down", "Enter", "--ignore-draft"], null],
      [["Down", "C-c", "--draft-wait", "5"], null],
    ])("asks Hmux to guard %j with a %s ms wait", (keys, wait) => {
      const keyCount = keys.filter((key) => !key.startsWith("--") && !/^[0-9]+$/.test(key)).length;
      const f = fixture({ response: wait ? guardedReceipt(keyCount) : undefined });
      const result = f.run(["worker", ...keys, "--json"]);
      expect(guardFlag(f)).toBe(wait);
      if (wait) {
        expect(result.status, result.stderr).toBe(0);
        expect(JSON.parse(result.stdout).receipt).toMatchObject({ atomic: true, draftGuarded: true });
      }
    });

    it("reports one draft-guarded write for the whole batch", () => {
      const f = fixture({ response: guardedReceipt() });
      const result = f.run(["worker", "Down", "Enter"]);
      expect(result.status, result.stderr).toBe(0);
      expect(result.stdout).toBe("Sent 2 key(s) · written_to_pty (one draft-guarded write)\n");
      expect(result.stderr).toBe("");
    });

    it("reports an Escape written on its own before the guarded rest", () => {
      const f = fixture({ response: { schemaVersion: 1, ok: true, sessionId: "session-1", workspaceId: "workspace-1",
        receipt: { terminalEpoch: "epoch-1", keys: ["21", "22", "22"].map((recordId) => ({ recordId, state: "written_to_pty" })),
          draftGuarded: true } } });
      const result = f.run(["worker", "Escape", "Up", "Enter"]);
      expect(result.status, result.stderr).toBe(0);
      expect(guardFlag(f)).toBe("30000");
      expect(result.stdout).toBe("Sent 3 key(s) · written_to_pty (draft-guarded, each Escape on its own)\n");
      expect(result.stderr).toBe("");
    });

    it("reports the Escape it wrote when the guarded rest is refused", () => {
      const f = fixture({ failure: true, response: { schemaVersion: 1, ok: false,
        error: { code: "hmux_input_draft_pending", message: "the target terminal is waiting for its user; nothing was written",
          keyIndex: 1, keyDeliveryState: "not_written", deliveryState: "partial" },
        receipt: { terminalEpoch: "epoch-1", keys: [{ recordId: "21", state: "written_to_pty" }], draftGuarded: true } } });
      const result = f.run(["worker", "Escape", "Enter", "--draft-wait", "1", "--json"]);
      expect(result.status).toBe(1);
      const report = JSON.parse(result.stdout);
      expect(report.error).toMatchObject({ code: "hmux_input_draft_pending", keyIndex: 1, deliveryState: "partial" });
      expect(report.receipt.keys).toHaveLength(1);
    });

    it("fails with nothing written while the terminal is the person's, and says how to proceed", () => {
      const f = fixture({ failure: true, response: { schemaVersion: 1, ok: false,
        error: { code: "hmux_input_draft_pending", message: "the target terminal is waiting for its user; nothing was written",
          keyIndex: 0, keyDeliveryState: "not_written", deliveryState: "not_written" },
        receipt: { terminalEpoch: "epoch-1", keys: [], draftGuarded: true } } });
      const result = f.run(["worker", "Down", "Enter", "--draft-wait", "1"]);
      expect(result.status).toBe(1);
      expect(result.stderr).toContain("hmux_input_draft_pending");
      expect(result.stderr).toContain("--ignore-draft writes the keys anyway");
      expect(result.stderr).toContain("(not_written)");
      expect(f.calls().filter((args) => args.includes("command-input"))).toHaveLength(1);
    });

    it("warns when a session's Host predates guarded keys and wrote them as typed", () => {
      const f = fixture({ response: { schemaVersion: 1, ok: true, sessionId: "session-1", workspaceId: "workspace-1",
        receipt: { terminalEpoch: "epoch-1", keys: ["11", "12"].map((recordId) => ({ recordId, state: "written_to_pty" })),
          draftGuarded: false } } });
      const result = f.run(["worker", "Down", "Enter"]);
      expect(result.status, result.stderr).toBe(0);
      expect(result.stderr).toContain("predates draft-guarded keys. Restart that session");
    });

    it("writes keys as typed with a warning when the selected hmux cannot guard them", () => {
      const f = fixture({ capabilities: ["semantic_key_input_v1"] });
      const result = f.run(["worker", "C-c", "Up", "Enter"]);
      expect(result.status, result.stderr).toBe(0);
      expect(guardFlag(f)).toBe(null);
      expect(result.stderr).toContain("the selected hmux predates draft-guarded keys. Update Hmux");
    });

    it.each([
      { keys: ["21", "22"].map((recordId) => ({ recordId, state: "written_to_pty" })), atomic: true, draftGuarded: true },
      { keys: ["21", "21"].map((recordId) => ({ recordId, state: "written_to_pty" })), draftGuarded: true },
      { keys: ["21", "21"].map((recordId) => ({ recordId, state: "written_to_pty" })) },
      { keys: ["22", "21"].map((recordId) => ({ recordId, state: "written_to_pty" })), draftGuarded: true },
    ])("does not claim delivery from an inconsistent guarded receipt: %j", (receipt) => {
      const f = fixture({ response: { schemaVersion: 1, ok: true, sessionId: "session-1", workspaceId: "workspace-1",
        receipt: { terminalEpoch: "epoch-1", ...receipt } } });
      const result = f.run(["worker", "Down", "Enter", "--json"]);
      expect(result.status).not.toBe(0);
      expect(JSON.parse(result.stdout).error.deliveryState).toBe("outcome_unknown");
    });

    it("does not accept a guarded receipt for a batch it did not guard", () => {
      const f = fixture({ response: guardedReceipt() });
      const result = f.run(["worker", "Down", "Up", "--json"]);
      expect(result.status).not.toBe(0);
      expect(JSON.parse(result.stdout).error.deliveryState).toBe("outcome_unknown");
    });
  });
});

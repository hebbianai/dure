import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import {
  collectAgentRuntimeCommand,
  formatAgentRuntimeCommand,
} from "../cli/lib/agent-runtime-command.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { remoteRefusalDetails } from "../cli/lib/backend-transport-error.mjs";
import { agentRuntimeTargetCheck } from "../cli/lib/contracts/agent-runtime.mjs";
import { createDureAgentRuntimeClient } from "../src/lib/ipc/dureAgentRuntime.ts";
import { runOf, sendBackend } from "./fixtures/send-backend.mjs";
import { installRemoteBackendFixture } from "./lib/dure-cli-ssh-fixture.mjs";
import {
  agentRuntimeBackendEnvelope,
  agentRuntimeProjectionContext,
  nativeRuntimeReceipt,
} from "../src/test/dureAgentRuntimeFixtures.ts";

const cliPath = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
const roots = [];
afterEach(() => {
  for (const root of roots.splice(0))
    rmSync(root, { recursive: true, force: true });
});
const receipt = {
  schemaVersion: 1,
  receipt: nativeRuntimeReceipt({ kind: "provider_default" }, 3, "launch-3"),
};
const projection = {
  ...receipt, state: "stable", projectionContext: agentRuntimeProjectionContext(),
};

describe("headless runtime command", () => {
  it.each([
    ["--project", "another-project"], ["-p", "another-project"],
    ["--path", "another-project"], ["--cwd", "another-project"],
    ["--project=another-project"], ["--path=another-project"], ["--cwd=another-project"],
  ].map((options) => ({ options })))(
    "refuses $options instead of silently restarting in the original project", ({ options }) => {
      const root = mkdtempSync(join(tmpdir(), "dure-project-resume."));
      roots.push(root);
      const fixture = installRemoteBackendFixture(root, [], {
        capabilities: ["agent_runtime.transition", "agent_runtime.wake"],
        results: { "agent_runtime.transition": receipt, "agent_runtime.wake": projection },
      });
      for (const args of [
        ["runtime", "switch", "agent-1", "terminal", "--backend", "remote-build"],
        ["runtime", "wake", "agent-1", "--operation-id", "sleep-1", "--expected-revision", "2", "--backend", "remote-build"],
        ["runs", "resume", "agent-1", "--confirm-restart", "--backend", "remote-build"],
        ["hmux", "rehost", "--name", "worker", "--confirm-restart"],
        ["hmux", "rehost", "start", "source", "--workspace", "workspace", "--operation-id", "move-1", "--confirm-restart"],
        ["hmux", "rehost", "retry", "source", "--workspace", "workspace", "--operation-id", "move-1", "--confirm-restart"],
      ]) {
        const run = spawnSync(process.execPath, [cliPath, ...args,
          ...options, "--json"], {
          encoding: "utf8", timeout: 15_000,
          env: { ...process.env, HOME: root, DURE_HOME: root,
            HMUX_DISCOVERY_ROOT: join(root, "discovery"), DURE_APP_CHANNEL: "stable",
            DURE_HMUX_BIN: join(root, "must-not-start-hmux"),
            DURE_SESSION_REQUEST_LOG: fixture.requestLog,
            DURE_BACKEND_SSH_REFERENCE_PROFILE: "remote-build",
            DURE_BACKEND_KNOWN_HOSTS_FILE: fixture.knownHostsFile,
            PATH: `${fixture.bin}:${process.env.PATH}` },
        });
        expect(run.status, run.stderr || run.stdout).toBe(2);
        expect(JSON.parse(run.stderr || run.stdout)).toMatchObject({
          error: { code: "conversation_project_move_unsupported" },
        });
        expect(existsSync(fixture.requestLog)).toBe(false);
      }
    },
  );

  it("prints journal-backed stop and wake outcomes without treating a request as cleanup", () => {
    const report = {
      ok: true, action: "idle", requestId: "outcome-observation",
      result: {
        schemaVersion: 1, configuration: "disabled", afterMs: null,
        observedAtMs: null, partial: false, reasonCode: null, agents: [],
        lastWeek: { rests: 12, wakes: 9, failedWakes: 1 },
        reclamation: {
          schemaVersion: 1, state: "available", observedAtMs: 500,
          scope: "latest_runtime_transition_admissions", scanned: 1, limit: 64,
          partial: false, reasonCode: null,
          entries: [{
            agentId: "agent-1", providerId: "codex", operationId: "sleep-1",
            journalRevision: 2, stage: "source_stopped", stopState: "completed",
            wakeState: "not_requested", sourceSessionId: "session-1",
            requestedAtMs: 100, updatedAtMs: 200, reasonCode: null,
          }],
        },
      },
    };
    const output = formatAgentRuntimeCommand(report);
    expect(output).toContain("sleep-1: source stop completed; wake not_requested");
    expect(output).toContain("Memory bytes and auxiliary-process release: unmeasured");
    expect(output).not.toContain("Wake: dure");
    expect(output).toContain("Last 7 days: 12 rested · 9 woken · 1 failed to wake");
    delete report.result.lastWeek;
    expect(formatAgentRuntimeCommand(report)).not.toContain("Last 7 days");
  });

  it.each(["local", "ssh"])("configures one durable backend idle policy over %s", async (kind) => {
    for (const enabled of [true, false]) {
      const policy = enabled ? { mode: "enabled", afterMs: 1_800_000 } : { mode: "disabled" };
      const result = {
        schemaVersion: 1, configuration: enabled ? "enabled" : "disabled",
        afterMs: enabled ? 1_800_000 : null, policyRevision: 1,
        observedAtMs: null, partial: false, reasonCode: null, agents: [],
      };
      const calls = [];
      const report = await collectAgentRuntimeCommand({
        args: enabled ? ["idle", "set", "1800000"] : ["idle", "disable"],
        expectedRevision: 0, requestId: "configure-policy",
        resolveBackend: async () => ({ profile: { id: "selected", transport: { kind } } }),
        requestBackend: async (_profile, request) => { calls.push(request); return { result }; },
      });
      expect(report).toMatchObject({ ok: true, result });
      expect(calls).toEqual([{
        requestId: "configure-policy", operation: "agent_runtime.idle.configure",
        requiredCapabilities: ["agent_runtime.idle.configure"],
        body: { schemaVersion: 1, expectedRevision: 0, policy },
      }]);
      expect(formatAgentRuntimeCommand(report)).toContain("Policy revision: 1");
    }
  });

  it.each([
    { args: ["idle", "disable"] },
    { args: ["idle", "set", "1000"] },
    { args: ["idle", "set", "01000"], expectedRevision: 0 },
    { args: ["idle", "set", "999"], expectedRevision: 0 },
    { args: ["idle", "set", "2592000001"], expectedRevision: 0 },
    { args: ["idle", "disable", "1000"], expectedRevision: 0 },
    { args: ["idle", "disable"], expectedRevision: -1 },
    { args: ["idle", "disable"], expectedRevision: Number.MAX_SAFE_INTEGER },
    { args: ["idle"], expectedRevision: 0 },
    { args: ["idle", "disable"], expectedRevision: 0, operationId: "sleep-1" },
  ])("rejects ambiguous or unfenced idle policy intent before transport: %j", async (input) => {
    const report = await collectAgentRuntimeCommand({ ...input, resolveBackend: async () => {
      throw new Error("invalid intent must not resolve a backend");
    } });
    expect(report).toMatchObject({ ok: false, error: { code: "runtime_command_invalid" } });
  });

  it.each([{ policyRevision: undefined }, { policyRevision: 2 }, { afterMs: 1000 }])(
    "rejects a configure response that does not receipt the exact policy write: %j", async (changes) => {
      const report = await collectAgentRuntimeCommand({
        args: ["idle", "disable"], expectedRevision: 0,
        resolveBackend: async () => ({ profile: { id: "selected" } }),
        requestBackend: async () => ({ result: {
          schemaVersion: 1, configuration: "disabled", afterMs: null, policyRevision: 1,
          observedAtMs: null, partial: false, reasonCode: null, agents: [], ...changes,
        } }),
      });
      expect(report).toMatchObject({ ok: false, error: { code: "runtime_response_invalid" } });
    },
  );

  it.each([
    { configuration: "enabled", afterMs: null },
    { configuration: "disabled", afterMs: 1_000 },
    { afterMs: 999 },
    { afterMs: 2_592_000_001 },
    { observedAtMs: 8_640_000_000_000_001 },
    { observedAtMs: undefined },
    { partial: undefined },
    { agents: Array.from({ length: 65 }, () => ({
      agentId: "agent-1", state: "observing", observedIdleMs: 0, reasonCode: null,
    })) },
    { agents: [{ agentId: "agent-1", state: "observing", observedIdleMs: -1, reasonCode: null }] },
  ])("rejects unusable idle observations without attempting cleanup: %j", async (changes) => {
    const calls = [];
    const report = await collectAgentRuntimeCommand({
      args: ["idle"],
      resolveBackend: async () => ({ profile: { id: "selected" } }),
      requestBackend: async (_profile, request) => {
        calls.push(request.operation);
        return { result: {
          schemaVersion: 1, configuration: "enabled", afterMs: 1_800_000,
          observedAtMs: null, partial: false, reasonCode: null, agents: [], ...changes,
        } };
      },
    });
    expect(report).toMatchObject({ ok: false, error: { code: "runtime_response_invalid" } });
    expect(calls).toEqual(["agent_runtime.idle.inspect"]);
    expect(formatAgentRuntimeCommand(report)).toContain("Inspect: dure runtime idle --backend selected");
  });

  it.each(["local", "ssh"])("observes automatic idle policy over %s without starting cleanup", async (kind) => {
    const result = {
      schemaVersion: 1, configuration: "enabled", afterMs: 1_800_000,
      observedAtMs: 42, partial: true, reasonCode: null,
      agents: [{ agentId: "agent-1", state: "protected", observedIdleMs: null,
        reasonCode: "agent_runtime_semantic_idle_unavailable" }],
    };
    const calls = [];
    const report = await collectAgentRuntimeCommand({
      args: ["idle"], requestId: "idle-observation",
      resolveBackend: async () => ({ profile: { id: "selected", transport: { kind } } }),
      requestBackend: async (_profile, request) => { calls.push(request); return { result }; },
    });
    expect(report).toMatchObject({ ok: true, result });
    expect(calls).toEqual([{
      requestId: "idle-observation", operation: "agent_runtime.idle.inspect",
      requiredCapabilities: ["agent_runtime.idle.inspect"], body: { schemaVersion: 1 },
    }]);
    expect(formatAgentRuntimeCommand(report)).toContain("partial page");
    expect(formatAgentRuntimeCommand(report)).toContain("agent_runtime_semantic_idle_unavailable");
    expect(formatAgentRuntimeCommand(report)).not.toContain("undefined");
  });

  it.each([
    { deferredTarget: { state: "unknown" } },
    { deferredTarget: { state: "waiting" }, journalRevision: 0 },
    { deferredTarget: { state: "waiting" }, operationId: "bad operation" },
    { deferredTarget: { state: "requested", operationId: "wake-1" } },
    { deferredTarget: { state: "waiting" }, stage: "committed" },
  ])("does not print an actionable wake from malformed deferred evidence: %j", async (changes) => {
    const result = {
      schemaVersion: 1, state: "transitioning", agentId: "agent-1",
      projectionContext: agentRuntimeProjectionContext(), operationId: "hibernate-1",
      journalRevision: 2, stage: "source_stopped", targetInteractionProfile: "native_cli",
      targetExecutionProfile: { kind: "provider_default" }, ...changes,
    };
    const report = await collectAgentRuntimeCommand({
      args: ["get", "agent-1"], resolveBackend: async () => ({ profile: { id: "selected" } }),
      requestBackend: async () => ({ result }),
    });
    expect(report).toMatchObject({ ok: true, result });
    expect(formatAgentRuntimeCommand(report)).not.toContain("Wake:");
    expect(formatAgentRuntimeCommand(report)).not.toContain("resting");
  });

  it("names the Agent holding a requested Chat wake and quotes the stop command on its backend", async () => {
    const result = {
      schemaVersion: 1, state: "transitioning", agentId: "agent-1",
      projectionContext: agentRuntimeProjectionContext(), operationId: "hibernate-1",
      journalRevision: 3, stage: "source_stopped", targetInteractionProfile: "structured_protocol",
      targetExecutionProfile: { kind: "provider_default" }, deferredTarget: { state: "requested" },
      conversationHolderSessionId: "session-held",
      conversationHolder: { agentId: "agent-2", name: "Review $(next)" },
    };
    const context = {
      resolveBackend: async () => ({ profile: { id: "selected" } }),
      loadAgentList: () => ({ state: "available", agents: [{ id: "agent-2", name: result.conversationHolder.name }] }),
    };
    const get = (changes) => collectAgentRuntimeCommand({
      ...context, args: ["get", "agent-1"],
      requestBackend: async () => ({ result: { ...result, ...changes } }),
    });
    const report = await get();
    const text = formatAgentRuntimeCommand(report);
    expect(text).toContain("Review $(next) is using this conversation. This agent continues once Review $(next) stops.");
    expect(text).toContain("dure stop 'Review $(next)' --backend selected");
    expect(text).not.toMatch(/session-held|Wake:/);
    expect(report.heldWake).toMatchObject({ sessionId: "session-held", holder: result.conversationHolder });
    for (const changes of [{ stage: "target_started" }, { conversationHolderSessionId: "bad\nidentity" }]) {
      expect((await get(changes)).heldWake).toBeUndefined();
    }
    const refused = (details) => remoteRefusalDetails({ id: "selected" }, {
      code: "hmux_managed_conversation_writer_conflict", message: "private", details,
    });
    // The transport has no name registry. The CLI can select by name once it checks its own list.
    expect(refused(result).remoteMessage).toContain("dure stop agent-2 --backend selected");
    const wake = await collectAgentRuntimeCommand({
      ...context, args: ["wake", "agent-1"], expectedRevision: 3, operationId: "hibernate-1",
      requestBackend: async () => { throw new BackendTransportError("backend_transport_remote_error", { details: refused(result) }); },
    });
    expect(wake.error.message).toBe(report.heldWake.message);
    expect(refused({ ...result, conversationHolderSessionId: "bad\nidentity" }).remoteMessage).toBeUndefined();
    for (const conversationHolder of [undefined, { agentId: "agent-2", name: "bad\nname" },
      { agentId: "invalid ID", name: "Review" }, { agentId: "agent-1", name: "Self" }]) {
      const fallback = await get({ conversationHolder });
      expect(fallback.heldWake.message).toBe("Another session is using this conversation. This agent continues once it stops.");
      expect(refused({ ...result, conversationHolder }).remoteMessage).toBe(fallback.heldWake.message);
    }
    result.conversationHolder.name = "--quiet";
    expect((await get()).heldWake.message)
      .toContain("dure stop --backend selected -- --quiet");
    // Unlisted Runs can take precedence over a unique name in the app.
    for (const kind of ["agent", "spawn"]) {
      result.conversationHolder.name = `${kind}-${"a".repeat(32)}`;
      expect((await get()).heldWake.message).toContain("dure stop agent-2 --backend selected");
    }
  });

  it("shows where a stopped Agent's conversation continued without claiming it still runs", async () => {
    const result = { schemaVersion: 1, state: "closed", agentId: "agent-1", stage: "stopped", closedBy: "runtime_stop",
      operationId: "stop-1", projectionContext: agentRuntimeProjectionContext(),
      source: { selectionRevision: 3, interactionProfile: "structured_protocol" },
      continuedIn: { agentId: "agent-2", name: "New Agent" } };
    const report = await collectAgentRuntimeCommand({
      args: ["get", "agent-1"], resolveBackend: async () => ({ profile: { id: "selected" } }),
      requestBackend: async () => ({ result }),
    });
    const text = formatAgentRuntimeCommand(report);
    expect(text).toContain("This conversation continued in New Agent");
    expect(text).toContain("dure runs open agent-2 --backend selected");
    expect(text).not.toMatch(/now runs|superseded|dure stop/);
  });

  it.each(["local", "ssh"])("uses journal-fenced hibernate and wake over %s without a second cleanup path", async (kind) => {
    const dormant = {
      schemaVersion: 1, state: "transitioning", agentId: "agent-1",
      projectionContext: agentRuntimeProjectionContext(),
      operationId: "hibernate-1", journalRevision: 2, stage: "source_stopped",
      targetInteractionProfile: "native_cli",
      targetExecutionProfile: { kind: "provider_default" },
      deferredTarget: { state: "waiting" }, restingSinceMs: Date.UTC(2026, 11, 24),
    };
    for (const action of ["hibernate", "wake"]) {
      const calls = [];
      const result = action === "hibernate" ? dormant : projection;
      const report = await collectAgentRuntimeCommand({
        args: [action, "agent-1"], expectedRevision: 2,
        operationId: action === "wake" ? "hibernate-1" : undefined,
        requestId: `one-${action}`,
        resolveBackend: async () => ({ profile: { id: "selected", transport: { kind } } }),
        requestBackend: async (_profile, request) => { calls.push(request); return { result }; },
      });
      expect(report).toMatchObject({ ok: true, result });
      expect(calls).toEqual([{
        requestId: `one-${action}`, operation: `agent_runtime.${action}`,
        requiredCapabilities: [`agent_runtime.${action}`],
        body: action === "hibernate"
          ? { schemaVersion: 1, agentId: "agent-1", expectedSourceRevision: 2 }
          : { schemaVersion: 1, agentId: "agent-1", operationId: "hibernate-1", expectedJournalRevision: 2 },
      }]);
      if (action === "hibernate") {
        expect(formatAgentRuntimeCommand(report)).toContain("agent-1: resting\n");
        expect(formatAgentRuntimeCommand(report)).toContain("Resting since: 2026-12-24T00:00:00.000Z");
        expect(formatAgentRuntimeCommand(report)).toContain("--operation-id hibernate-1 --expected-revision 2");
        expect(formatAgentRuntimeCommand(report)).toContain("--backend selected");
        // One that its backend doesn't say rests, such as a Chat that ended at its limit.
        const { restingSinceMs: _since, ...waiting } = result;
        expect(formatAgentRuntimeCommand({ ...report, result: waiting })).toContain("agent-1: dormant\n");
        expect(formatAgentRuntimeCommand({ ...report, result: waiting })).not.toContain("Resting since:");
      }
    }
  });

  it("asks a backend that can wake after the stop to restart the agent in one request", async () => {
    const calls = [];
    const report = await collectAgentRuntimeCommand({
      args: ["hibernate", "agent-1"], expectedRevision: 2, wakeAfterStop: true, requestId: "update-1",
      resolveBackend: async () => ({ profile: { id: "selected", transport: { kind: "local" } } }),
      requestBackend: async (_profile, request) => { calls.push(request); return { result: projection }; },
    });
    expect(report).toMatchObject({ ok: true, result: projection });
    expect(calls).toEqual([{
      requestId: "update-1", operation: "agent_runtime.hibernate",
      requiredCapabilities: ["agent_runtime.hibernate", "agent_runtime.hibernate.wake_after_stop.v1"],
      body: { schemaVersion: 1, agentId: "agent-1", expectedSourceRevision: 2, wakeAfterStop: true },
    }]);
    expect(formatAgentRuntimeCommand(report)).not.toContain("resting");
  });

  it("says an agent whose restart the backend refused after its stop sleeps, with the wake to run", async () => {
    const asleep = {
      schemaVersion: 1, state: "transitioning", agentId: "agent-1",
      projectionContext: agentRuntimeProjectionContext(),
      operationId: "update-op", journalRevision: 2, stage: "source_stopped",
      targetInteractionProfile: "native_cli",
      targetExecutionProfile: { kind: "provider_default" },
      deferredTarget: { state: "waiting" },
    };
    const operations = [];
    const report = await collectAgentRuntimeCommand({
      args: ["hibernate", "agent-1"], expectedRevision: 2, wakeAfterStop: true, requestId: "update-2",
      resolveBackend: async () => ({ profile: { id: "selected", transport: { kind: "local" } } }),
      requestBackend: async (_profile, request) => {
        operations.push(request.operation);
        if (request.operation === "agent_runtime.projection.inspect") return { result: asleep };
        throw new BackendTransportError("backend_transport_remote_error", {
          details: { code: "agent_runtime_target_deferred" },
        });
      },
    });
    expect(report).toMatchObject({ ok: false, error: { remoteCode: "agent_runtime_target_deferred" } });
    expect(operations).toEqual(["agent_runtime.hibernate", "agent_runtime.projection.inspect"]);
    expect(report.error.message).toContain("refused to start it again, so it sleeps until it is woken");
    expect(report.error.message).toContain(
      "Wake it with: dure runtime wake agent-1 --operation-id update-op --expected-revision 2 --backend selected");
  });

  it("names the restart's target failure when the restart parks the agent", async () => {
    const parked = {
      schemaVersion: 1, state: "transitioning", agentId: "agent-1",
      projectionContext: agentRuntimeProjectionContext(),
      operationId: "update-op", journalRevision: 4, stage: "repair_required",
      targetInteractionProfile: "native_cli",
      targetExecutionProfile: { kind: "provider_default" },
      targetFailure: { kind: "launch_failed", providerCode: "provider_exited" },
    };
    const operations = [];
    const report = await collectAgentRuntimeCommand({
      args: ["hibernate", "agent-1"], expectedRevision: 2, wakeAfterStop: true, requestId: "update-4",
      resolveBackend: async () => ({ profile: { id: "selected", transport: { kind: "local" } } }),
      requestBackend: async (_profile, request) => {
        operations.push(request.operation);
        if (request.operation === "agent_runtime.projection.inspect") return { result: parked };
        throw new BackendTransportError("backend_transport_remote_error", {
          details: { code: "agent_runtime_repair_required" },
        });
      },
    });
    expect(report).toMatchObject({ ok: false, error: { remoteCode: "agent_runtime_repair_required" } });
    expect(operations).toEqual(["agent_runtime.hibernate", "agent_runtime.projection.inspect"]);
    expect(formatAgentRuntimeCommand(report)).toContain("Target failed: launch_failed (provider_exited)");
    expect(formatAgentRuntimeCommand(report)).toContain("Inspect: dure runtime get agent-1 --backend selected");
  });

  const checkWords = "can't be used on this backend: its folder has its own files, folders or links where Dure " +
    "shares the provider's, so leave active files intact and use another account or sign in separately.";
  it.each([
    ["names what to fix in the switched-to login's folder", "credential_overlay_wrong_type", "work",
      `The login of work ${checkWords}`],
    ["reads as before for a check this client doesn't know", "credential_overlay_new_check", "work", undefined],
    // Another change parked since: its target is not this switch's.
    ["names no check of another change's target", "credential_overlay_wrong_type", "other", undefined],
  ])("%s (#2662)", async (_, check, target, words) => {
    const parked = {
      schemaVersion: 1, state: "transitioning", agentId: "agent-1",
      projectionContext: agentRuntimeProjectionContext(),
      operationId: "switch-op", journalRevision: 4, stage: "repair_required",
      targetInteractionProfile: "native_cli",
      targetExecutionProfile: { kind: "credential_reference", reference_id: target, credential_generation: "generation-2" },
      targetFailure: { kind: "credential_unavailable", providerCode: "provider_credential_profile_unavailable", check },
    };
    const report = await collectAgentRuntimeCommand({
      args: ["switch", "agent-1", "terminal"], account: "work", credentialGeneration: "generation-2",
      expectedRevision: 2, requestId: "switch-4",
      resolveBackend: async () => ({ profile: { id: "selected", transport: { kind: "local" } } }),
      requestBackend: async (_profile, request) => {
        if (request.operation === "agent_runtime.projection.inspect") return { result: parked };
        throw new BackendTransportError("backend_transport_remote_error", {
          details: { code: "agent_runtime_repair_required" },
        });
      },
    });
    const text = formatAgentRuntimeCommand(report);
    expect(text).toContain("Target failed: credential_unavailable (provider_credential_profile_unavailable)");
    if (words) expect(text).toContain(words);
    else expect(text).not.toContain("can't be used on this backend");
    // Only a login the account registry refused names a check; a stale one
    // is fixed by switching again, not in its folder.
    for (const kind of ["launch_failed", "credential_stale"]) {
      expect(agentRuntimeTargetCheck({ ...parked, targetFailure: { ...parked.targetFailure, kind } }))
        .toBeUndefined();
    }
  });

  it("names the session's own login when a restart on it parked for a check of its folder (#2662)", async () => {
    const parked = {
      schemaVersion: 1, state: "transitioning", agentId: "agent-1",
      projectionContext: agentRuntimeProjectionContext(),
      operationId: "update-op", journalRevision: 4, stage: "repair_required",
      targetInteractionProfile: "native_cli",
      targetExecutionProfile: { kind: "credential_reference", reference_id: "home", credential_generation: "generation-1" },
      targetFailure: { kind: "credential_unavailable", providerCode: "provider_credential_profile_unavailable",
        check: "credential_overlay_wrong_type" },
    };
    const report = await collectAgentRuntimeCommand({
      args: ["hibernate", "agent-1"], expectedRevision: 2, wakeAfterStop: true, requestId: "update-5",
      resolveBackend: async () => ({ profile: { id: "selected", transport: { kind: "local" } } }),
      requestBackend: async (_profile, request) => {
        if (request.operation === "agent_runtime.projection.inspect") return { result: parked };
        throw new BackendTransportError("backend_transport_remote_error", {
          details: { code: "agent_runtime_repair_required" },
        });
      },
    });
    const text = formatAgentRuntimeCommand(report);
    expect(text).toContain(`The session's account ${checkWords}`);
    expect(text).not.toContain("The login of");
  });

  it("tells a restart refused at a usage limit to run again after its next turn", async () => {
    const report = await collectAgentRuntimeCommand({
      args: ["hibernate", "agent-1"], expectedRevision: 2, wakeAfterStop: true, requestId: "update-3",
      resolveBackend: async () => ({ profile: { id: "selected", transport: { kind: "local" } } }),
      requestBackend: async () => {
        throw new BackendTransportError("backend_transport_remote_error", {
          details: { code: "agent_runtime_source_busy", reasonCode: "agent_provider_limit" },
        });
      },
    });
    expect(report).toMatchObject({ ok: false, error: { reasonCode: "agent_provider_limit" } });
    expect(report.error.message).toContain("stopped at its account's usage limit");
    expect(report.error.message).toContain("Nothing was stopped. ");
    expect(report.error.message).not.toContain("switched");
    expect(report.error.message).toContain("so it restarts only after its next turn");
    expect(report.error.message).toContain(
      "Run the same command again after its next turn, which it takes when it continues after the limit resets " +
      "or when you message it.");
    expect(report.error.message).not.toContain("once the limit has reset");
    expect(report.error.message).not.toContain("answer or stop it inside the session");
  });

  it.each([
    { args: ["hibernate", "agent-1"] },
    { args: ["hibernate", "agent-1"], expectedRevision: 0 },
    { args: ["wake", "agent-1"], expectedRevision: 2, operationId: "hibernate-1", wakeAfterStop: true },
    { args: ["switch", "agent-1", "chat"], wakeAfterStop: true },
    { args: ["hibernate", "agent-1"], expectedRevision: 2, wakeAfterStop: "yes" },
    { args: ["wake", "agent-1"], expectedRevision: 2 },
    { args: ["wake", "agent-1"], expectedRevision: 1.5, operationId: "hibernate-1" },
    { args: ["hibernate", "bad agent"], expectedRevision: 2 },
    { args: ["wake", "agent-1"], expectedRevision: 2, operationId: "bad operation" },
    { args: ["hibernate", "agent-1"], expectedRevision: 2, conversationId: "conversation-1" },
    { args: ["wake", "agent-1"], expectedRevision: 2, operationId: "sleep-1", conversationId: "" },
    { args: ["wake", "agent-1"], expectedRevision: 2, operationId: "sleep-1", conversationId: " conversation-1" },
  ])("rejects unfenced lifecycle input before resolving a backend: %j", async (input) => {
    let resolutions = 0;
    const report = await collectAgentRuntimeCommand({
      ...input, resolveBackend: async () => { resolutions++; return {}; },
    });
    expect(report).toMatchObject({ ok: false, error: { code: "runtime_command_invalid" } });
    expect(resolutions).toBe(0);
  });

  it.each(["local", "ssh"])("accepts additive runtime metadata over %s without sending it back", async (kind) => {
    const result = { ...projection, futureObservation: "not an execution input", receipt: { ...projection.receipt, futureObservation: true } };
    const calls = [];
    const report = await collectAgentRuntimeCommand({
      args: ["get", "agent-1"],
      resolveBackend: async () => ({ profile: { id: "selected", transport: { kind } } }),
      requestBackend: async (_profile, request) => {
        calls.push(request);
        return { result };
      },
    });
    expect(report).toMatchObject({ ok: true, result });
    expect(calls).toHaveLength(1);
    expect(JSON.stringify(calls)).not.toContain("futureObservation");
  });

  it.each(["local", "ssh"])("reads canonical Agent workspace identity over %s in one request", async (kind) => {
    const context = agentRuntimeProjectionContext();
    const result = { ...receipt, state: "stable", projectionContext: context };
    const calls = [];
    const report = await collectAgentRuntimeCommand({
      args: ["get", "agent-1"],
      resolveBackend: async () => ({ profile: { id: "selected", transport: { kind } } }),
      requestBackend: async (_profile, request) => {
        calls.push(request);
        return { result };
      },
    });
    expect(report).toMatchObject({ ok: true, result: { projectionContext: context } });
    expect(calls).toHaveLength(1);
    expect(calls[0].operation).toBe("agent_runtime.projection.inspect");
  });

  it("accepts the same structured transition receipt as the desktop client", async () => {
    const result = agentRuntimeBackendEnvelope().result;
    const report = await collectAgentRuntimeCommand({
      args: ["switch", "agent-1", "chat"],
      resolveBackend: async () => ({ profile: { id: "selected" } }),
      requestBackend: async () => ({ result }),
    });
    expect(report).toMatchObject({ ok: true, result });
    expect(formatAgentRuntimeCommand(report)).toContain(
      "stable (structured_protocol)",
    );
  });

  it.each([
    { schemaVersion: 1, state: "unmanaged", agentId: "another-agent" },
    {
      schemaVersion: 1,
      state: "stable",
      receipt: agentRuntimeBackendEnvelope({ agentId: "another-agent" }).result.receipt,
    },
    { schemaVersion: 1, state: "stable" },
    { schemaVersion: 2, state: "unmanaged", agentId: "agent-1" },
    { ...receipt, state: "stable" },
    { ...projection, projectionContext: agentRuntimeProjectionContext("another-agent") },
    { ...projection, projectionContext: agentRuntimeProjectionContext("agent-1", "codex") },
    { ...projection, projectionContext: {
      ...projection.projectionContext,
      workspace: { ...projection.projectionContext.workspace, workspaceId: "another-workspace" },
    } },
    { ...projection, projectionContext: {
      ...projection.projectionContext,
      project: { ...projection.projectionContext.project, projectId: "another-project" },
    } },
  ])("rejects a mismatched or malformed inspection envelope: %j", async (result) => {
    const report = await collectAgentRuntimeCommand({
      args: ["get", "agent-1"],
      resolveBackend: async () => ({ profile: { id: "selected" } }),
      requestBackend: async () => ({ result }),
    });
    expect(report).toMatchObject({
      ok: false,
      error: { code: "runtime_response_invalid" },
    });
    await expect(createDureAgentRuntimeClient({
      invokeCommand: async () => ({ ...agentRuntimeBackendEnvelope(), result }),
    }).inspect("agent-1")).rejects.toMatchObject({
      code: "agent_runtime_transition_response_invalid",
    });
  });

  it.each(["local", "ssh"])(
    "sends one semantic target through %s without frontend repair planning",
    async (kind) => {
      const calls = [];
      const report = await collectAgentRuntimeCommand({
        args: ["switch", "agent-1", "terminal"],
        requestId: "same-target-request",
        resolveBackend: async () => ({
          profile: { id: "selected", transport: { kind } },
        }),
        requestBackend: async (profile, request) => {
          calls.push({ profile, request });
          return { backend: { id: "selected" }, result: receipt };
        },
      });
      expect(report).toMatchObject({
        ok: true,
        result: receipt,
        requestId: "same-target-request",
      });
      expect(calls).toEqual([
        {
          profile: { id: "selected", transport: { kind }, deadlineMs: 185_000 },
          request: {
            requestId: "same-target-request",
            operation: "agent_runtime.transition",
            requiredCapabilities: ["agent_runtime.transition"],
            body: {
              schemaVersion: 1,
              agentId: "agent-1",
              targetInteractionProfile: "native_cli",
            },
          },
        },
      ]);
    },
  );

  // A change waits for the Agent's lock, which an attach may hold for 90
  // seconds, and the backend answers it within 180.
  it.each([
    ["a switch", 185_000, { args: ["switch", "agent-1", "terminal"] }],
    ["a hibernate", 185_000, { args: ["hibernate", "agent-1"], expectedRevision: 1 }],
    ["a wake", 185_000, { args: ["wake", "agent-1"], operationId: "operation-1", expectedRevision: 1 }],
    ["a read", 45_000, { args: ["get", "agent-1"] }],
    ["a read of the idle policy", 45_000, { args: ["idle"] }],
    ["a switch with its own limit", 2_500, { args: ["switch", "agent-1", "terminal"], deadlineMs: 2_500 }],
  ])("gives %s %i ms, whatever the saved profile says", async (_name, expected, command) => {
    const limits = [];
    await collectAgentRuntimeCommand({
      ...command,
      resolveBackend: async () => ({ profile: { id: "selected", transport: { kind: "local" }, deadlineMs: 10_000 } }),
      requestBackend: async (profile, _request, options) => {
        limits.push(Math.min(profile.deadlineMs, options.deadlineMs));
        return { backend: { id: "selected" }, result: {} };
      },
    });
    expect(limits).toEqual([expected]);
  });

  it("projects a parked operation as state rather than successful replacement", async () => {
    const result = {
      schemaVersion: 1,
      state: "transitioning",
      projectionContext: agentRuntimeProjectionContext(),
      agentId: "agent-1",
      stage: "repair_required",
      operationId: "parked",
      journalRevision: 2,
      targetInteractionProfile: "native_cli",
      targetExecutionProfile: { kind: "provider_default" },
      targetFailure: { kind: "launch_failed", providerCode: "provider_exited" },
    };
    const report = await collectAgentRuntimeCommand({
      args: ["get", "agent-1"],
      resolveBackend: async () => ({ profile: { id: "selected" } }),
      requestBackend: async (_profile, request) => {
        expect(request.operation).toBe("agent_runtime.projection.inspect");
        return { result };
      },
    });
    expect(report).toMatchObject({ ok: true, result });
    expect(formatAgentRuntimeCommand(report)).toContain("transitioning");
    expect(formatAgentRuntimeCommand(report)).toContain(
      "Stage: repair_required",
    );
    expect(formatAgentRuntimeCommand(report)).toContain("Operation: parked");
    expect(formatAgentRuntimeCommand(report)).toContain(
      "Target failed: launch_failed (provider_exited)",
    );
    expect(formatAgentRuntimeCommand(report)).toContain(
      "Recover: dure runs resume agent-1 --backend selected",
    );
  });

  it("does not turn response loss into another mutation", async () => {
    let calls = 0;
    const report = await collectAgentRuntimeCommand({
      args: ["switch", "agent-1", "chat"],
      requestId: "lost-response",
      resolveBackend: async () => ({ profile: { id: "selected" } }),
      requestBackend: async () => {
        calls++;
        throw new BackendTransportError("backend_transport_remote_error", {
          details: { code: "agent_runtime_repair_in_progress" },
        });
      },
    });
    expect(calls).toBe(1);
    expect(report).toMatchObject({ ok: false, requestId: "lost-response" });
    expect(formatAgentRuntimeCommand(report)).toContain(
      "agent_runtime_repair_in_progress",
    );
    expect(formatAgentRuntimeCommand(report)).toContain(
      "dure runtime get agent-1",
    );
  });

  it("says what a switch the backend already admitted waits on, once, without sending it again (#2662)", async () => {
    const refusedWith = async (pendingCheck) => {
      let calls = 0;
      const report = await collectAgentRuntimeCommand({
        args: ["switch", "agent-1", "chat"],
        requestId: "admitted-switch",
        resolveBackend: async () => ({ profile: { id: "selected" } }),
        requestBackend: async () => {
          calls++;
          throw new BackendTransportError("backend_transport_remote_error", {
            details: { code: "provider_credential_profile_unavailable", pendingCheck },
          });
        },
      });
      expect(calls).toBe(1);
      return report;
    };
    const report = await refusedWith("provider_account_login_exposed");
    expect(report).toMatchObject({ ok: false, error: { pendingCheck: "provider_account_login_exposed" } });
    expect(formatAgentRuntimeCommand(report)).toContain(
      "provider_credential_profile_unavailable: The switch is under way. It finishes once the account is signed in again.",
    );
    // A check this client doesn't word reads as before.
    const other = await refusedWith("provider_account_login_v9");
    expect(other.error.message).not.toContain("under way");
  });

  it("names the account a switch goes to when that login kept the session, and only then (#2662)", async () => {
    const keptWith = (more) => collectAgentRuntimeCommand({
      args: ["switch", "agent-1", "chat"], account: "work", credentialGeneration: "generation-2",
      expectedRevision: 2, requestId: "kept-switch",
      resolveBackend: async () => ({ profile: { id: "selected", transport: { kind: "local" } } }),
      requestBackend: async () => {
        throw new BackendTransportError("backend_transport_remote_error", {
          details: { code: "agent_runtime_source_retained", disposition: "terminal",
            reasonCode: "codex_app_server_credential_unavailable", ...more },
        });
      },
    });
    const target = await keptWith({ reasonLogin: "target" });
    expect(target).toMatchObject({ ok: false, error: { reasonLogin: "target" } });
    expect(target.error.message).toBe("“work” is signed out where the session runs, so the session stays on " +
      "its current login and nothing was stopped or changed.");
    // A backend that doesn't say whose login it was means the session's own.
    const own = await keptWith({});
    expect(own.error.message).toContain("The session's provider says nobody is signed in to its account.");
    expect(own.error.message).not.toContain("work");
    // A cause nobody can act on is passed on, and worded as none (#4040).
    const unexplained = await keptWith({ reasonCode: undefined });
    const caused = await keptWith({ reasonCode: undefined, keptCause: "host_reports_change" });
    expect(caused).toMatchObject({ ok: false, error: { keptCause: "host_reports_change" } });
    expect(caused.error.message).toBe(unexplained.error.message);
    // Another reason found on that login isn't worded as the session's own.
    const folder = await keptWith({ reasonCode: "managed_provider_credential_unavailable", reasonLogin: "target" });
    expect(folder.error.message).toContain("The session could not be stopped safely");
    expect(folder.error.message).not.toContain("The session's account");
  });

  it.each(["switch", "hibernate"])("names why a busy source refused runtime %s", async (action) => {
    const report = await collectAgentRuntimeCommand({
      args: action === "switch" ? ["switch", "agent-1", "chat"] : ["hibernate", "agent-1"],
      expectedRevision: 3,
      requestId: "busy-source",
      resolveBackend: async () => ({ profile: { id: "selected" } }),
      requestBackend: async () => {
        throw new BackendTransportError("backend_transport_remote_error", {
          details: { code: "agent_runtime_source_busy", reasonCode: "controller_input_pending" },
        });
      },
    });
    expect(report.error).toMatchObject({ remoteCode: "agent_runtime_source_busy",
      reasonCode: "controller_input_pending" });
    const output = formatAgentRuntimeCommand(report);
    expect(output).toContain("agent_runtime_source_busy (controller_input_pending): The session has typed input that was not submitted.");
    // Each change says what it didn't do (#2662).
    expect(output).toContain(action === "switch" ? "Nothing was stopped or switched." : "Nothing was stopped. ");
    if (action === "hibernate") expect(output).not.toContain("switched");
    expect(output).not.toContain("the backend rejected the request");
  });

  it.each([
    ["agent_runtime_provider_conversation_unavailable", "This runtime has no provider conversation to resume"],
    ["agent_runtime_transition_request_invalid", "Older backends refuse a runtime with no provider conversation"],
  ])("explains that runtime hibernate refused %s and names the removal that retires it", async (code, reason) => {
    const command = (action) => collectAgentRuntimeCommand({
      args: action === "switch" ? ["switch", "agent-1", "chat"] : ["hibernate", "agent-1"],
      expectedRevision: 1,
      requestId: "fresh-source",
      resolveBackend: async () => ({ profile: { id: "selected" } }),
      requestBackend: async () => {
        throw new BackendTransportError("backend_transport_remote_error", { details: { code } });
      },
    });
    const report = await command("hibernate");
    expect(report).toMatchObject({ ok: false, error: { remoteCode: code } });
    const output = formatAgentRuntimeCommand(report);
    expect(output).toContain(`${code}: `);
    expect(output).toContain(reason);
    expect(output).toContain("nothing was stopped.");
    expect(output).toContain("run dure remove agent-1 --yes with DURE_BACKEND_PROFILE=selected.");
    expect(output).not.toContain("the backend rejected the request");
    // Other runtime commands keep the transport's own text for this code.
    expect(formatAgentRuntimeCommand(await command("switch"))).not.toContain("dure remove");
  });

  it.each([
    ["agent_runtime_provider_conversation_unavailable", "Dure knows no conversation to restart this runtime in"],
    ["agent_runtime_transition_request_invalid", "The backend refused to record this restart."],
  ])("explains a restart that wakes after its stop refused %s without offering a removal", async (code, reason) => {
    const report = await collectAgentRuntimeCommand({
      args: ["hibernate", "agent-1"],
      expectedRevision: 1,
      wakeAfterStop: true,
      requestId: "fresh-restart",
      resolveBackend: async () => ({ profile: { id: "selected" } }),
      requestBackend: async () => {
        throw new BackendTransportError("backend_transport_remote_error", { details: { code } });
      },
    });
    expect(report).toMatchObject({ ok: false, error: { remoteCode: code } });
    const output = formatAgentRuntimeCommand(report);
    expect(output).toContain(`${code}: ${reason}`);
    expect(output).toContain("Nothing was stopped.");
    expect(output).not.toContain("no provider conversation to resume");
    expect(output).not.toContain("dure remove");
  });

  it("rejects an unknown target before resolving or starting a backend", async () => {
    const report = await collectAgentRuntimeCommand({
      args: ["switch", "agent-1", "automatic"],
      resolveBackend: () => {
        throw new Error("unexpected backend resolution");
      },
      requestBackend: () => {
        throw new Error("unexpected request");
      },
    });
    expect(report).toMatchObject({
      ok: false,
      error: { code: "runtime_command_invalid" },
    });
  });

  it.each(["get", "switch", "hibernate", "hibernate --wake-after-stop", "wake", "idle", "idle set", "idle disable"])("runs runtime %s through SSH without an app registry", (action) => {
    const root = mkdtempSync(join(tmpdir(), "dure-runtime-command."));
    roots.push(root);
    const idle = action.startsWith("idle");
    const configure = idle && action !== "idle";
    const hibernate = action.startsWith("hibernate");
    const operation = idle ? `agent_runtime.idle.${configure ? "configure" : "inspect"}` : action === "get" ? "agent_runtime.projection.inspect" :
      action === "switch" ? "agent_runtime.transition" : hibernate ? "agent_runtime.hibernate" : `agent_runtime.${action}`;
    const result = idle ? {
      schemaVersion: 1, configuration: action === "idle set" ? "enabled" : "disabled",
      afterMs: action === "idle set" ? 1_800_000 : null,
      ...(configure ? { policyRevision: 1 } : {}),
      observedAtMs: null, partial: false, reasonCode: null, agents: [],
    } : action === "switch" ? receipt : projection;
    const capabilities = [operation, ...(action === "hibernate" ? [] : hibernate ? ["agent_runtime.hibernate.wake_after_stop.v1"] : [])];
    const fixture = installRemoteBackendFixture(root, [], { capabilities });
    writeFileSync(
      join(fixture.bin, "ssh"),
      `#!/usr/bin/env node
const fs = require("node:fs");
const request = JSON.parse(fs.readFileSync(0, "utf8"));
fs.appendFileSync(process.env.DURE_SESSION_REQUEST_LOG, JSON.stringify(request) + "\\n");
process.stdout.write(JSON.stringify({
  schemaVersion: 1, apiVersion: "dure.backend-transport/v1", kind: "dure.backend.response",
  requestId: request.requestId,
  backend: { id: "remote-backend", generation: "remote-generation-1", protocol: { major: 1, minor: 0 }, capabilities: ${JSON.stringify(capabilities)}, observedAtMs: Date.now() },
  result: ${JSON.stringify(result)},
}));
`,
    );
    const run = spawnSync(
      process.execPath,
      [
        cliPath,
        "runtime",
        ...action.split(" "),
        ...(idle ? [] : ["agent-1"]),
        ...(action === "idle set" ? ["1800000"] : []),
        ...(configure ? ["--expected-revision", "0"] : []),
        ...(action === "switch" ? ["terminal"] : []),
        ...(hibernate || action === "wake" ? ["--expected-revision", "2"] : []),
        ...(action === "wake" ? ["--operation-id", "sleep-1", "--conversation-id", "conversation-1"] : []),
        "--backend",
        "remote-build",
        "--idempotency-key",
        "cli-target-1",
        "--json",
      ],
      {
        encoding: "utf8",
        timeout: 15_000,
        env: {
          ...process.env,
          DURE_HOME: root,
          DURE_APP_CHANNEL: "stable",
          DURE_SESSION_REQUEST_LOG: fixture.requestLog,
          DURE_BACKEND_SSH_REFERENCE_PROFILE: "remote-build",
          DURE_BACKEND_KNOWN_HOSTS_FILE: fixture.knownHostsFile,
          PATH: `${fixture.bin}:${process.env.PATH}`,
        },
      },
    );
    expect(run.status, run.stderr || run.stdout).toBe(0);
    expect(JSON.parse(run.stdout)).toMatchObject({ ok: true, result });
    const request = JSON.parse(readFileSync(fixture.requestLog, "utf8"));
    expect(request).toMatchObject({
      requestId: "cli-target-1",
      operation,
    });
    if (hibernate) {
      expect(request.body).toEqual({ schemaVersion: 1, agentId: "agent-1", expectedSourceRevision: 2,
        ...(action === "hibernate" ? {} : { wakeAfterStop: true }) });
    }
    if (action === "idle") expect(request.body).toEqual({ schemaVersion: 1 });
    if (configure) expect(request.body).toEqual({
      schemaVersion: 1, expectedRevision: 0,
      policy: action === "idle set" ? { mode: "enabled", afterMs: 1_800_000 } : { mode: "disabled" },
    });
    if (action === "wake") expect(request.body).toEqual({ schemaVersion: 1, agentId: "agent-1", operationId: "sleep-1", expectedJournalRevision: 2, expectedProviderConversationRef: "conversation-1" });
    expect(existsSync(join(root, "agents.json"))).toBe(false);
  });

  it("advertises runtime commands without connecting to a backend", () => {
    const run = spawnSync(process.execPath, [cliPath, "runtime", "--help"], {
      encoding: "utf8",
      timeout: 5_000,
    });
    expect(run.status).toBe(0);
    expect(run.stdout).toContain(
      "dure runtime switch <agent-id> chat|terminal",
    );
  });
});

describe("exact runtime account switch", () => {
  it.each([
    { account: "work" },
    { account: "work", expectedRevision: 1 },
    { account: "work", expectedRevision: 0, credentialGeneration: "gen-1" },
    { account: "work", expectedRevision: 1, credentialGeneration: "" },
    { account: "default", expectedRevision: 1, credentialGeneration: "gen-1" },
    { credentialGeneration: "gen-1" },
    { args: ["get", "agent-1"], account: "default", expectedRevision: 1 },
  ])("refuses an incomplete account/revision fence before transport: %j", async (input) => {
    const report = await collectAgentRuntimeCommand({ args: ["switch", "agent-1", "terminal"], ...input,
      resolveBackend: async () => { throw new Error("must not contact backend"); } });
    expect(report).toMatchObject({ ok: false, error: { code: "runtime_command_invalid" } });
  });

  it.each(["claude", "codex"])("sends the same %s credential transition body as the UI client", async (providerId) => {
    const targetExecutionProfile = { kind: "credential_reference", reference_id: "work", credential_generation: "gen-1" };
    const result = { schemaVersion: 1, receipt: { ...nativeRuntimeReceipt(targetExecutionProfile, 2, "switch-1"), providerId } };
    let cliBody;
    const report = await collectAgentRuntimeCommand({ args: ["switch", "agent-1", "terminal"],
      account: "work", credentialGeneration: "gen-1", expectedRevision: 1, requestId: "switch-1",
      resolveBackend: async () => ({ profile: { id: "local" } }),
      requestBackend: async (_profile, request) => { cliBody = request.body; return { result }; },
    });
    expect(report).toMatchObject({ ok: true, requestId: "switch-1", result });
    const envelope = { ...agentRuntimeBackendEnvelope(), result };
    let uiBody;
    const client = createDureAgentRuntimeClient({ invokeCommand: async (_command, args) => {
      uiBody = args.body;
      return envelope;
    } });
    await client.transition({ agentId: "agent-1", targetInteractionProfile: "native_cli",
      expectedSourceRevision: 1, targetExecutionProfile, routeAuthority: envelope.routeAuthority });
    expect(cliBody).toEqual(uiBody);
    expect(cliBody).toEqual({ schemaVersion: 1, agentId: "agent-1", targetInteractionProfile: "native_cli",
      expectedSourceRevision: 1, targetExecutionProfile });
  });

  // An agent stopped at one group's limit goes on with another model (#4621).
  const switchModel = async (input) => {
    const calls = [];
    const report = await collectAgentRuntimeCommand({ args: ["switch", "agent-1", "terminal"], requestId: "model-1", ...input,
      resolveBackend: async () => ({ profile: { id: "local" } }),
      requestBackend: async (_profile, request) => { calls.push(request); return { result: receipt }; } });
    return { report, calls };
  };

  it.each([
    [{ model: "gemini-4-neon" }, { model: "gemini-4-neon" }],
    [{ model: "gemini-4-neon", effort: "low" }, { model: "gemini-4-neon", effort: "low" }],
  ])("asks once for exactly what %j names, so a replay sends the same request", async (input, targetLaunchSelection) => {
    const { report, calls } = await switchModel(input);
    expect(report).toMatchObject({ ok: true, requestId: "model-1" });
    expect(calls.map(({ operation, body }) => [operation, body])).toEqual([["agent_runtime.transition",
      { schemaVersion: 1, agentId: "agent-1", targetInteractionProfile: "native_cli", targetLaunchSelection }]]);
  });

  it.each([
    { model: "" }, { model: "two words" }, { model: "gemini-4-neon", effort: "" },
    // Alone it would take the model back to the default.
    { effort: "low" },
    { args: ["get", "agent-1"], model: "gemini-4-neon" },
    { args: ["switch", "agent-1", "chat"], model: "gemini-4-neon", provider: "codex", account: "codex-work",
      credentialGeneration: "gen-1", expectedRevision: 1 },
  ])("refuses a model or effort it can't pass on before transport: %j", async (input) => {
    const { report, calls } = await switchModel(input);
    expect(report).toMatchObject({ ok: false, error: { code: "runtime_command_invalid" } });
    expect(calls).toEqual([]);
  });

  // A Chat goes on with another provider on one of its logins (#2857).
  const codexMove = (providerId = "codex") => {
    const targetExecutionProfile = { kind: "credential_reference", reference_id: "codex-work", credential_generation: "gen-1" };
    const { receipt } = agentRuntimeBackendEnvelope().result;
    return { targetExecutionProfile, result: { schemaVersion: 1, receipt: { ...receipt, providerId,
      executionProfile: targetExecutionProfile, providerConversationRef: null,
      authority: { ...receipt.authority, binding: { ...receipt.authority.binding, providerId,
        executionProfile: targetExecutionProfile, providerConversationRef: null } } } } };
  };

  it("asks a backend that moves agents between providers to go on with another", async () => {
    const { targetExecutionProfile, result } = codexMove();
    const calls = [];
    const report = await collectAgentRuntimeCommand({ args: ["switch", "agent-1", "chat"],
      account: "codex-work", credentialGeneration: "gen-1", provider: "codex", expectedRevision: 1,
      requestId: "move-1", resolveBackend: async () => ({ profile: { id: "local" } }),
      requestBackend: async (_profile, request) => { calls.push(request); return { result }; } });
    expect(report).toMatchObject({ ok: true, requestId: "move-1", result });
    expect(calls).toHaveLength(1);
    expect(calls[0].requiredCapabilities).toEqual(["agent_runtime.transition",
      "agent_runtime.transition.provider_move.v1"]);
    expect(calls[0].body).toEqual({ schemaVersion: 1, agentId: "agent-1", targetInteractionProfile: "structured_protocol",
      expectedSourceRevision: 1, targetExecutionProfile, targetProviderId: "codex" });
  });

  it.each([
    ["codex", "agent_runtime.transition.provider_move.terminal.v1"],
    ["claude", "agent_runtime.transition.provider_move.terminal.to_claude.v1"],
  ])("asks for a terminal's move to %s only a backend that takes one", async (provider, capability) => {
    const calls = [];
    await collectAgentRuntimeCommand({ args: ["switch", "agent-1", "terminal"],
      account: "work", credentialGeneration: "gen-1", provider, expectedRevision: 1,
      resolveBackend: async () => ({ profile: { id: "local" } }),
      requestBackend: async (_profile, request) => { calls.push(request); return { result: {} }; } });
    expect(calls[0].requiredCapabilities).toEqual(["agent_runtime.transition",
      capability]);
    expect(calls[0].body).toMatchObject({ targetInteractionProfile: "native_cli", targetProviderId: provider });
  });

  it("asks for a Chat's move to Claude only a backend that takes one", async () => {
    const { result } = codexMove("claude");
    const calls = [];
    const report = await collectAgentRuntimeCommand({ args: ["switch", "agent-1", "chat"],
      account: "codex-work", credentialGeneration: "gen-1", provider: "claude", expectedRevision: 1,
      resolveBackend: async () => ({ profile: { id: "local" } }),
      requestBackend: async (_profile, request) => { calls.push(request); return { result }; } });
    expect(report).toMatchObject({ ok: true, result });
    expect(calls.map(({ requiredCapabilities }) => requiredCapabilities)).toEqual([["agent_runtime.transition",
      "agent_runtime.transition.provider_move.to_claude.v1"]]);
    expect(calls[0].body).toMatchObject({ targetInteractionProfile: "structured_protocol", targetProviderId: "claude" });
  });

  it("refuses a provider move's answer that names another provider", async () => {
    const { result } = codexMove("claude");
    const report = await collectAgentRuntimeCommand({ args: ["switch", "agent-1", "chat"],
      account: "codex-work", credentialGeneration: "gen-1", provider: "codex", expectedRevision: 1,
      resolveBackend: async () => ({ profile: { id: "local" } }), requestBackend: async () => ({ result }) });
    expect(report).toMatchObject({ ok: false, error: { code: "runtime_response_invalid" } });
  });

  it.each([
    { args: ["switch", "agent-1", "chat"], provider: "codex" },
    { args: ["switch", "agent-1", "chat"], provider: "", account: "codex-work", credentialGeneration: "gen-1", expectedRevision: 1 },
    { args: ["get", "agent-1"], provider: "codex" },
  ])("refuses a provider move without an account before transport: %j", async (input) => {
    const report = await collectAgentRuntimeCommand({ ...input,
      resolveBackend: async () => { throw new Error("must not contact backend"); } });
    expect(report).toMatchObject({ ok: false, error: { code: "runtime_command_invalid" } });
  });

  // The backend commits a Terminal target whose provider exited as it started,
  // so recovery can resume it. The command must not call that a running switch.
  const switched = (transport, observeNativeTarget) => {
    const targetExecutionProfile = { kind: "credential_reference", reference_id: "work", credential_generation: "gen-1" };
    const result = { schemaVersion: 1, receipt: nativeRuntimeReceipt(targetExecutionProfile, 2, "switch-1") };
    return collectAgentRuntimeCommand({ args: ["switch", "agent-1", "terminal"],
      account: "work", credentialGeneration: "gen-1", expectedRevision: 1, requestId: "switch-1",
      resolveBackend: async () => ({ profile: { id: "local", transport: { kind: transport } } }),
      requestBackend: async () => ({ result }), observeNativeTarget });
  };

  it("names the exact resume when the switched provider exited as it started", async () => {
    const observed = [];
    const report = await switched("local", async (receipt) => { observed.push(receipt); return true; });
    expect(observed[0].authority.authority.binding.sessionId).toBe("runtime-native-1");
    expect(report).toMatchObject({ ok: false, targetExited: true, result: { receipt: { selectionRevision: 2 } },
      error: { code: "agent_runtime_target_exited" } });
    expect(report.error.message).toContain("dure runs resume agent-1 --confirm-restart --backend local");
    expect(formatAgentRuntimeCommand(report)).toContain("agent_runtime_target_exited: The switch was saved");
    // Neither that session nor a Chat one takes the first prompt that says
    // what was scheduled.
    const scheduled = { ...report.result, receipt: { ...report.result.receipt, scheduledBeforeRestart: [] } };
    expect(formatAgentRuntimeCommand(report)).not.toContain("was not told");
    expect(formatAgentRuntimeCommand({ ...report, result: scheduled })).toContain("the new session was not told");
    const started = (interactionProfile) => formatAgentRuntimeCommand({ ...report, ok: true, targetExited: undefined,
      result: { ...scheduled, receipt: { ...scheduled.receipt, authority: { interactionProfile } } } });
    expect(started("structured_protocol")).toContain("the new session was not told");
    expect(started("native_cli")).not.toContain("was not told");
  });

  it.each([
    ["a running target", "local", async () => false],
    ["an SSH backend", "ssh", async () => { throw new Error("must not inspect a remote host's session here"); }],
    ["no local observer", "local", undefined],
  ])("reports the switch unchanged for %s", async (_label, transport, observe) => {
    const report = await switched(transport, observe);
    expect(report).toMatchObject({ ok: true, result: { receipt: { selectionRevision: 2 } } });
    expect(report.targetExited).toBeUndefined();
  });

  it("prints agent names ahead of IDs in runtime, convergence and rehost text output (#1351)", async () => {
    const { formatAgentRuntimeConvergence } = await import("../cli/lib/agent-runtime-convergence.mjs");
    const { formatManagedRehostNamed } = await import("../cli/lib/managed-rehost-named.mjs");
    const { formatNameCandidates } = await import("../cli/lib/managed-rehost-preview.mjs");

    const agentId = "agent-51528e3b9058e6eae9e6cd867c9813d9";
    const registry = { agents: [{ id: agentId, name: "claude-1" }] };

    const runtimeText = formatAgentRuntimeCommand({
      ok: true,
      action: "get",
      agentId,
      requestId: "req-1",
      result: { state: "stable", receipt: { authority: { interactionProfile: "native_cli" }, selectionRevision: 3 } },
    }, { registry });
    expect(runtimeText.split("\n")[0]).toBe("claude-1: stable (native_cli)");
    expect(runtimeText).toContain(`ID: ${agentId}`);

    const idleText = formatAgentRuntimeCommand({
      ok: true,
      action: "idle",
      requestId: "req-2",
      result: {
        configuration: "enabled", afterMs: 60000, policyRevision: 1, observedAtMs: 1000, partial: false,
        agents: [{ agentId, state: "active", reasonCode: null, observedIdleMs: 500 }],
      },
    }, { registry });
    expect(idleText).toContain("claude-1: active · 500 ms observed idle");
    expect(idleText).not.toContain(agentId);

    const converged = formatAgentRuntimeConvergence({
      ok: true,
      agentId,
      agentName: "claude-1",
      expected: { credentialId: "cred-1", conversationId: "conv-1", sourceSessionId: "s-1" },
      authority: { sessionId: "s-2", workspaceId: "w-1", selectionRevision: 4 },
    });
    expect(converged.split("\n")[0]).toBe("Agent claude-1 converged");
    expect(converged).toContain(`ID: ${agentId}`);

    const rehostText = formatManagedRehostNamed({
      ok: true,
      state: "completed",
      agentId,
      agentName: "claude-1",
      nativeExecution: "completed",
      publication: "published",
      receipt: { sourceStopReceipt: { sessionId: "s-1" }, replacementReceipt: { sessionId: "s-2" } },
    });
    expect(rehostText.split("\n")[0]).toBe("claude-1: rehost completed (s-1 -> s-2)");
    expect(rehostText).toContain(`ID: ${agentId}`);

    const candidates = formatNameCandidates([
      { agentId, name: "claude-1", project: "dure", providerId: "claude", sessionId: "s-1", retry: ["runs", "resume", agentId] },
    ]);
    expect(candidates[0]).toBe("  claude-1\t51528e3b\tdure\tclaude\ts-1");
  });
});

// get reads one Agent by the beginning of its ID too, as text shows it; the
// transitions keep whole IDs, fenced by the revision they read (#2924).
describe("runtime get by the beginning of an Agent ID", () => {
  const part = (head) => head.padEnd(32, "0");
  const run = (head, name = "builder") => runOf({ agentId: `agent-${part(head)}`, operationId: `spawn-${part(head)}`, name });
  const get = (f, agentId, agentList = { state: "absent", agents: [] }) => collectAgentRuntimeCommand({
    args: ["get", agentId], resolveBackend: async () => f.backend, requestBackend: f.requestBackend,
    loadAgentList: () => agentList });
  const inspected = (f) => f.requests.filter((request) => request.operation === "agent_runtime.projection.inspect")
    .map((request) => request.body.agentId);
  const listedAgent = (head, extra = {}) =>
    ({ id: `agent-${part(head)}`, name: "lister", project: "qa", sessionId: `session-${part(head)}`, ...extra });

  it("reads the one Agent it fits by its whole ID", async () => {
    const f = sendBackend({ runs: [run("970661a0"), run("12345678", "far")] });
    const report = await get(f, "970661");
    expect(report).toMatchObject({ ok: true, agentId: `agent-${part("970661a0")}` });
    expect(inspected(f)).toEqual([`agent-${part("970661a0")}`]);
  });

  it("reads none of several it fits, and names each by the characters that tell them apart", async () => {
    const f = sendBackend({ runs: [run("970661a0"), run("970661ff")] });
    const report = await get(f, "970661");
    expect(report).toMatchObject({ ok: false, agentId: "970661", error: { code: "run_selector_ambiguous" } });
    // --json keeps whole IDs.
    expect(report.error.candidates.map((candidate) => candidate.retry))
      .toEqual([`agent-${part("970661a0")}`, `agent-${part("970661ff")}`].map((id) =>
        ["runtime", "get", id, "--backend", "local"]));
    const lines = formatAgentRuntimeCommand(report).split("\n");
    expect(lines.slice(0, 5)).toEqual([
      "run_selector_ambiguous: 2 Runs match 970661. Retry with one of them:",
      "  builder\tqa\tsucceeded", "    dure runtime get 970661a0 --backend local",
      "  builder\tqa\tsucceeded", "    dure runtime get 970661ff --backend local",
    ]);
    // Nor does it print the refused command as the one to inspect with.
    expect(lines.slice(5).filter((line) => !line.startsWith("Request: "))).toEqual([]);
    expect(inspected(f)).toEqual([]);
  });

  it("refuses a word that names one Agent and begins another's ID", async () => {
    const named = runOf({ agentId: `agent-${part("12345678")}`, operationId: `spawn-${part("12345678")}`, name: "970661a0" });
    const f = sendBackend({ runs: [run("970661a0"), named] });
    const report = await get(f, "970661a0");
    expect(report.error.message).toBe("2 Agents match 970661a0: by name and by the beginning of an ID. Retry with one of them:");
    expect(formatAgentRuntimeCommand(report)).toContain("    dure runtime get 12345678 --backend local\n");
    expect(formatAgentRuntimeCommand(report)).toContain("    dure runtime get 970661a00 --backend local\n");
  });

  it("reads a whole ID, or a name, as it was given, with no Run record read", async () => {
    const f = sendBackend({ runs: [run("970661a0")] });
    await get(f, `agent-${part("970661a0")}`);
    await get(f, "agent-1");
    expect(inspected(f)).toEqual([`agent-${part("970661a0")}`, "agent-1"]);
    expect(f.requests.filter((request) => request.operation === "agent_spawn.list")).toEqual([]);
  });

  it("weighs the Agents of the app's list it may run, each retried by its ID, since get takes no name", async () => {
    const f = sendBackend({ runs: [run("970661a0")] });
    const report = await get(f, "970661", { state: "available", agents: [listedAgent("970661bb")] });
    expect(report.error.message).toBe("2 Agents match 970661. Retry with one of them:");
    const text = formatAgentRuntimeCommand(report);
    expect(text).toContain("    dure runtime get 970661a0 --backend local\n");
    expect(text).toContain("    dure runtime get 970661bb --backend local\n");
    expect(text).not.toContain("get lister");
    // An Agent the list places on another backend is not read here.
    const there = listedAgent("970661bb", { runtimeBinding: { source: "ssh", hostId: "host-1", backendProfileId: "gpu-box" } });
    const g = sendBackend({ runs: [run("970661a0")] });
    expect(await get(g, "970661", { state: "available", agents: [there] })).toMatchObject({ ok: true,
      agentId: `agent-${part("970661a0")}` });
  });

  it("selects none where nothing fits, the app's list was read in part, or the records can't be read", async () => {
    const f = sendBackend({ runs: [run("970661a0")] });
    const none = await get(f, "abcdef");
    expect(none.error).toEqual({ code: "run_not_found", message: "No Agent on backend local has an ID that begins with abcdef." });
    expect(formatAgentRuntimeCommand(none)).not.toContain("Inspect:");
    const partial = await get(f, "970661", { state: "partial", agents: [] });
    expect(partial.error.code).toBe("agent_list_incomplete");
    expect(inspected(f)).toEqual([]);
    const refused = await collectAgentRuntimeCommand({ args: ["get", "970661"], resolveBackend: async () => f.backend,
      requestBackend: async () => { throw new BackendTransportError("backend_transport_capability_missing"); } });
    expect(refused).toMatchObject({ ok: false, error: { code: "backend_transport_capability_missing" } });
  });
});

import { describe, expect, it, vi } from "vitest";
import { collectAgentRun } from "../cli/lib/agent-run.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { CHILD_RESULT_POLICY_CAPABILITY } from "../cli/lib/run-child-results.mjs";
import { RECOVERY_BOUNDARY_CAPABILITY } from "../cli/lib/recovery-pin.mjs";
import { collectRunsCommand, formatRunsCommand, parseRunsOptions } from "../cli/lib/runs-command.mjs";
import { canonicalNativeReceipt, request, succeededNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";

// The fixture receipts carry this prompt's digest.
const PROMPT = "never serialize this prompt";

const capable = (capabilities) => ({
  profile: { id: "local", transport: { kind: "local" }, expected: { capabilities } },
});

/** A backend that plans and starts Runs and keeps each Agent's choice. With
 * `unlisted`, every Agent runs on an account the recovery list leaves out,
 * held for the reason `unlisted` names. */
function pinBackend({ pinFailure, unlisted = false } = {}) {
  let preview;
  const pins = new Map();
  const requestBackend = vi.fn(async (_profile, envelope) => {
    switch (envelope.operation) {
      case "agent_recovery.pin.put":
        if (pinFailure) throw pinFailure;
        pins.set(envelope.body.agentId, envelope.body.pinned ? 7 : null);
      // falls through
      case "agent_recovery.pin.get": {
        const choice = pins.get(envelope.body.agentId);
        const pinnedAtMs = choice ?? null;
        const kept = pinnedAtMs !== null ? "pinned"
          : unlisted && choice === undefined ? (unlisted === true ? "unlisted" : unlisted) : undefined;
        return { result: { schemaVersion: 1, agentId: envelope.body.agentId, pinned: pinnedAtMs !== null,
          pinnedAtMs, ...(kept ? { kept } : {}) } };
      }
      case "agent_spawn.child_result_policy.put":
        return { result: { schemaVersion: 1, operationId: envelope.body.operationId, agentId: preview.plan.agentId,
          notify: envelope.body.notify, updatedAtMs: 5 } };
      default:
        break;
    }
    if (envelope.operation === "agent_spawn.preview") preview = canonicalNativeReceipt(envelope.body);
    const completed = succeededNativeReceipt();
    completed.plan = preview.plan;
    return {
      backend: { id: "fixture", generation: "fixture-1", protocol: { major: 1, minor: 0 },
        capabilities: ["agent_spawn.preview.v2", "agent_spawn.apply"], observedAtMs: Date.now() },
      result: { schemaVersion: 1, receipt: envelope.operation === "agent_spawn.preview" ? preview : completed },
    };
  });
  return requestBackend;
}

const operations = (requestBackend) => requestBackend.mock.calls.map(([, envelope]) => envelope.operation);

describe("dure run --no-recovery", () => {
  it("pins the planned Agent before its Run starts", async () => {
    const requestBackend = pinBackend();
    const { report } = await collectAgentRun({ ...request(), prompt: PROMPT, noRecovery: true,
      backend: capable([RECOVERY_BOUNDARY_CAPABILITY]), requestBackend });
    expect(report.receipt.state).toBe("succeeded");
    const calls = requestBackend.mock.calls.map(([, envelope]) => envelope);
    expect(operations(requestBackend)).toEqual(["agent_spawn.preview", "agent_recovery.pin.put", "agent_spawn.apply"]);
    expect(calls[1]).toMatchObject({ requiredCapabilities: [RECOVERY_BOUNDARY_CAPABILITY],
      body: { schemaVersion: 1, agentId: report.receipt.plan.agentId, pinned: true } });
  });

  it("records the notify policy and the pin, each before the Run starts", async () => {
    const requestBackend = pinBackend();
    const { report } = await collectAgentRun({ ...request(), prompt: PROMPT, noRecovery: true, notify: "attention",
      backend: capable([CHILD_RESULT_POLICY_CAPABILITY, RECOVERY_BOUNDARY_CAPABILITY]), requestBackend });
    expect(report.receipt.state).toBe("succeeded");
    expect(operations(requestBackend)).toEqual(["agent_spawn.preview", "agent_spawn.child_result_policy.put",
      "agent_recovery.pin.put", "agent_spawn.apply"]);
  });

  it("plans nothing on a backend that can't keep an Agent on its account", async () => {
    const requestBackend = pinBackend();
    const { report } = await collectAgentRun({ ...request(), prompt: PROMPT, noRecovery: true,
      backend: capable([]), requestBackend });
    expect(report.error).toMatchObject({ code: "backend_capability_unsupported",
      details: { capability: RECOVERY_BOUNDARY_CAPABILITY } });
    expect(requestBackend).not.toHaveBeenCalled();
  });

  it("does not start a planned Run whose pin was not recorded", async () => {
    const requestBackend = pinBackend({ pinFailure: new BackendTransportError("backend_transport_remote_error",
      { details: { code: "provider_recovery_store_failed", disposition: "retry_same" } }) });
    const { report } = await collectAgentRun({ ...request(), prompt: PROMPT, noRecovery: true,
      backend: capable([RECOVERY_BOUNDARY_CAPABILITY]), requestBackend });
    expect(report.error.message).toContain("did not record its recovery pin");
    expect(report.error.message).toContain("same --idempotency-key");
    expect(operations(requestBackend)).not.toContain("agent_spawn.apply");
  });
});

describe("dure runs recovery", () => {
  function runsFixture(capabilities, backendOptions) {
    const receipt = succeededNativeReceipt();
    const plan = receipt.plan;
    const entry = { operationId: receipt.operationId, agentId: plan.agentId, name: plan.request.agentName,
      providerId: plan.request.providerId, workspaceId: plan.workspaceId, projectId: plan.authority.projectId,
      launchState: receipt.state, createdAtMs: receipt.createdAtMs, updatedAtMs: receipt.updatedAtMs };
    const pins = pinBackend(backendOptions);
    const requestBackend = vi.fn(async (profile, envelope) => envelope.operation === "agent_spawn.list"
      ? { result: { schemaVersion: 1, runs: [entry], nextCursor: null } }
      : pins(profile, envelope));
    const run = (args) => collectRunsCommand({ opts: parseRunsOptions(args),
      resolveBackend: async () => capable(capabilities), requestBackend });
    return { entry, requestBackend, run };
  }

  it("shows and changes whether recovery may move the Agent", async () => {
    const test = runsFixture([RECOVERY_BOUNDARY_CAPABILITY]);
    const shown = await test.run(["recovery", test.entry.name]);
    expect(shown).toMatchObject({ ok: true, action: "recovery", pin: { pinned: false, pinnedAtMs: null } });
    expect(formatRunsCommand(shown)).toBe(`${test.entry.name}: automatic account recovery on`);
    const off = await test.run(["recovery", test.entry.name, "off"]);
    expect(off.pin).toMatchObject({ agentId: test.entry.agentId, pinned: true, pinnedAtMs: 7 });
    expect(formatRunsCommand(off)).toBe(`${test.entry.name}: automatic account recovery off ` +
      "(kept on its account since 1970-01-01T00:00:00.007Z)");
    const [, put] = test.requestBackend.mock.calls.at(-1);
    expect(put).toMatchObject({ operation: "agent_recovery.pin.put",
      body: { schemaVersion: 1, agentId: test.entry.agentId, pinned: true } });
    expect((await test.run(["recovery", test.entry.name, "on"])).pin.pinned).toBe(false);
  });

  it("says an Agent on an account the recovery list leaves out stays until on", async () => {
    const test = runsFixture([RECOVERY_BOUNDARY_CAPABILITY], { unlisted: true });
    const shown = await test.run(["recovery", test.entry.name]);
    expect(shown.pin).toMatchObject({ pinned: false, pinnedAtMs: null, kept: "unlisted" });
    expect(formatRunsCommand(shown)).toBe(`${test.entry.name}: automatic account recovery off ` +
      "(its account is not on the recovery list; on lets recovery move it)");
    const on = await test.run(["recovery", test.entry.name, "on"]);
    expect(on.pin).toEqual({ schemaVersion: 1, agentId: test.entry.agentId, pinned: false, pinnedAtMs: null });
    expect(formatRunsCommand(on)).toBe(`${test.entry.name}: automatic account recovery on`);
  });

  it("reads a hold a newer backend names as kept on its account", async () => {
    const test = runsFixture([RECOVERY_BOUNDARY_CAPABILITY], { unlisted: "some_later_reason" });
    const shown = await test.run(["recovery", test.entry.name]);
    expect(formatRunsCommand(shown)).toBe(`${test.entry.name}: automatic account recovery off (kept on its account)`);
  });

  it("refuses an unknown value before asking the backend", async () => {
    const test = runsFixture([RECOVERY_BOUNDARY_CAPABILITY]);
    expect((await test.run(["recovery", test.entry.name, "pinned"])).error.code).toBe("runs_request_invalid");
    expect(test.requestBackend).not.toHaveBeenCalled();
  });

  it("names an older backend instead of sending what it can't serve", async () => {
    const test = runsFixture([]);
    const refused = await test.run(["recovery", test.entry.name, "off"]);
    expect(refused.error).toMatchObject({ code: "backend_capability_unsupported",
      details: { capability: RECOVERY_BOUNDARY_CAPABILITY } });
    expect(operations(test.requestBackend)).not.toContain("agent_recovery.pin.put");
  });
});

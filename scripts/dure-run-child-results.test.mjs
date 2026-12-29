import { describe, expect, it, vi } from "vitest";
import { collectAgentRun, formatAgentRun } from "../cli/lib/agent-run.mjs";
import { parseOpts } from "../cli/lib/cli-options.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import {
  CHILD_RESULT_POLICY_CAPABILITY, FINAL_RESPONSE_CAPABILITY, formatFinalResponse, runNotifyPolicy, runNotifications,
} from "../cli/lib/run-child-results.mjs";
import { collectRunsCommand, formatRunsCommand, parseRunsOptions, runsCommandExitCode } from "../cli/lib/runs-command.mjs";
import { canonicalNativeReceipt, request, succeededNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";

// The fixture receipts carry this prompt's digest.
const PROMPT = "never serialize this prompt";

const capable = (capabilities) => ({
  profile: { id: "local", transport: { kind: "local" }, expected: { capabilities } },
});

function spawnBackend({ policyFailure } = {}) {
  let preview;
  const requestBackend = vi.fn(async (_profile, envelope) => {
    if (envelope.operation === "agent_spawn.child_result_policy.put") {
      if (policyFailure) throw policyFailure;
      return { result: { schemaVersion: 1, operationId: envelope.body.operationId, agentId: preview.plan.agentId,
        notify: envelope.body.notify, updatedAtMs: 5 } };
    }
    if (envelope.operation === "agent_spawn.preview") {
      const { notifyBatchMs, ...body } = envelope.body;
      preview = canonicalNativeReceipt(body);
    }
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

describe("dure run --notify", () => {
  it("records the planned Run's policy before the child starts", async () => {
    const requestBackend = spawnBackend();
    const { report } = await collectAgentRun({ ...request(), prompt: PROMPT, notify: "attention",
      backend: capable([CHILD_RESULT_POLICY_CAPABILITY]), requestBackend });
    expect(report.receipt.state).toBe("succeeded");
    const calls = requestBackend.mock.calls.map(([, envelope]) => envelope);
    expect(calls.map((envelope) => envelope.operation))
      .toEqual(["agent_spawn.preview", "agent_spawn.child_result_policy.put", "agent_spawn.apply"]);
    expect(calls[1]).toMatchObject({
      requiredCapabilities: [CHILD_RESULT_POLICY_CAPABILITY],
      body: { schemaVersion: 1, operationId: calls[2].body.operationId, notify: "attention" },
    });
  });

  it("records it too when the parent is an agent of this computer and the Run is on another backend (#3523)", async () => {
    const parent = { clientId: "computer-0123456789", agentId: "agent-lead" };
    const requestBackend = spawnBackend();
    const { report } = await collectAgentRun({ ...request(), prompt: PROMPT, parent, notify: "attention",
      backend: capable([CHILD_RESULT_POLICY_CAPABILITY]), requestBackend,
      recordRun: async () => parent, introduce: async () => parent });
    expect(report.receipt.state).toBe("succeeded");
    expect(requestBackend.mock.calls.map(([, envelope]) => envelope.operation))
      .toEqual(["agent_spawn.preview", "agent_spawn.child_result_policy.put", "agent_spawn.apply"]);
  });

  it("sends no policy when --notify is not given", async () => {
    const requestBackend = spawnBackend();
    const { report } = await collectAgentRun({ ...request(), prompt: PROMPT, backend: capable([]), requestBackend });
    expect(report.receipt.state).toBe("succeeded");
    expect(requestBackend.mock.calls.map(([, envelope]) => envelope.operation))
      .toEqual(["agent_spawn.preview", "agent_spawn.apply"]);
  });

  it("plans nothing on a backend that can't record the policy", async () => {
    const requestBackend = spawnBackend();
    const { report } = await collectAgentRun({ ...request(), prompt: PROMPT, notify: "none",
      backend: capable([]), requestBackend });
    expect(report.kind).toBe("dure.agent_spawn.error");
    expect(report.error).toMatchObject({ code: "backend_capability_unsupported",
      details: { capability: CHILD_RESULT_POLICY_CAPABILITY } });
    expect(requestBackend).not.toHaveBeenCalled();
  });

  // The parent as resolveRunParentAcrossBackends names it: an agent on the
  // Run's backend, or one of this computer for a Run on another (#1799).
  it.each([
    ["on the Run's backend", { session: { sessionId: "session-lead", workspaceId: "workspace-lead" } }],
    ["on this computer, for a Run on another backend", { clientId: "computer-0123456789", agentId: "agent-lead" }],
  ])("records every mode for a parent %s (#3523)", (_label, parent) => {
    for (const mode of ["all", "attention", "none"]) expect(runNotifyPolicy(mode, parent)).toBe(mode);
    expect(runNotifyPolicy(undefined, parent)).toBeUndefined();
  });

  it("has nothing to record for none without a parent, and refuses the modes that need one (#3523)", () => {
    expect(runNotifyPolicy("none", undefined)).toBeUndefined();
    expect(runNotifyPolicy(undefined, undefined)).toBeUndefined();
    for (const mode of ["all", "attention"]) {
      expect(() => runNotifyPolicy(mode, undefined)).toThrow(expect.objectContaining({
        code: "run_notify_parent_missing", message: expect.stringContaining(`--notify ${mode} needs a parent`) }));
    }
  });

  it("keeps the recovery advice when recording the policy times out after preview", async () => {
    const requestBackend = spawnBackend({ policyFailure: new BackendTransportError("backend_transport_timeout") });
    const { report } = await collectAgentRun({ ...request(), prompt: PROMPT, notify: "none",
      backend: capable([CHILD_RESULT_POLICY_CAPABILITY]), requestBackend });
    expect(requestBackend.mock.calls.map(([, envelope]) => envelope.operation))
      .toEqual(["agent_spawn.preview", "agent_spawn.child_result_policy.put"]);
    expect(formatAgentRun(report)).toContain("did not record its notify policy");
  });

  it("does not start a planned Run whose policy was refused", async () => {
    const requestBackend = spawnBackend({ policyFailure: new BackendTransportError("backend_transport_remote_error",
      { details: { code: "child_result_policy_parent_missing", disposition: "terminal" } }) });
    const { report } = await collectAgentRun({ ...request(), prompt: PROMPT, notify: "none",
      backend: capable([CHILD_RESULT_POLICY_CAPABILITY]), requestBackend });
    expect(report.kind).toBe("dure.agent_spawn.error");
    expect(report.error).toMatchObject({ code: "backend_transport_remote_error",
      remoteCode: "child_result_policy_parent_missing" });
    expect(report.error.message).toContain("planned but not started");
    expect(report.error.message).toContain("(child_result_policy_parent_missing)");
    expect(report.error.message).toContain("same --idempotency-key");
    expect(requestBackend.mock.calls.map(([, envelope]) => envelope.operation))
      .not.toContain("agent_spawn.apply");
  });
});

function runsFixture(capabilities) {
  const receipt = succeededNativeReceipt();
  const plan = receipt.plan;
  const entry = { operationId: receipt.operationId, agentId: plan.agentId, name: plan.request.agentName,
    providerId: plan.request.providerId, workspaceId: plan.workspaceId, projectId: plan.authority.projectId,
    launchState: receipt.state, createdAtMs: receipt.createdAtMs, updatedAtMs: receipt.updatedAtMs };
  let notify = "all";
  let answer = { schemaVersion: 1, agentId: plan.agentId, interface: "terminal", response: "Done.\n\nDetails.",
    truncated: false };
  const requestBackend = vi.fn(async (_profile, envelope) => {
    switch (envelope.operation) {
      case "agent_runtime.inbox_wake_policy.get":
      case "agent_runtime.inbox_wake_policy.put":
        return { result: { schemaVersion: 1, agentId: entry.agentId, batchMs: envelope.body.batchMs ?? null } };
      case "agent_spawn.list":
        return { result: { schemaVersion: 1, runs: [entry], nextCursor: null } };
      case "agent_spawn.child_result_policy.put":
        notify = envelope.body.notify;
      // falls through
      case "agent_spawn.child_result_policy.get":
        return { result: { schemaVersion: 1, operationId: entry.operationId, agentId: entry.agentId, notify,
          updatedAtMs: notify === "all" ? null : 9 } };
      case "agent_runtime.final_response.read":
        return { result: answer };
      default:
        throw new Error(`unexpected ${envelope.operation}`);
    }
  });
  const backend = capable(capabilities);
  const run = (args, environment = {}) => collectRunsCommand({ environment, opts: parseRunsOptions(args), resolveBackend: async () => backend,
    requestBackend });
  return { entry, requestBackend, run, setAnswer: (value) => { answer = { ...answer, ...value }; } };
}

describe("dure runs notify", () => {
  it("shows and changes which outcomes reach a child Run's parent", async () => {
    const test = runsFixture([CHILD_RESULT_POLICY_CAPABILITY]);
    const shown = await test.run(["notify", test.entry.name]);
    expect(shown).toMatchObject({ ok: true, action: "notify", policy: { notify: "all", updatedAtMs: null } });
    expect(formatRunsCommand(shown)).toBe(`${test.entry.name}: notify all`);
    const changed = await test.run(["notify", test.entry.name, "attention"]);
    expect(changed.policy.notify).toBe("attention");
    expect(runsCommandExitCode(changed)).toBe(0);
    const [, put] = test.requestBackend.mock.calls.at(-1);
    expect(put).toMatchObject({ operation: "agent_spawn.child_result_policy.put",
      requiredCapabilities: [CHILD_RESULT_POLICY_CAPABILITY],
      body: { schemaVersion: 1, operationId: test.entry.operationId, notify: "attention" } });
  });

  it("refuses an unknown mode before asking the backend", async () => {
    const test = runsFixture([CHILD_RESULT_POLICY_CAPABILITY]);
    const refused = await test.run(["notify", test.entry.name, "final"]);
    expect(refused.error.code).toBe("runs_request_invalid");
    expect(test.requestBackend).not.toHaveBeenCalled();
  });

  it("names an older backend instead of sending what it can't serve", async () => {
    const test = runsFixture([]);
    const refused = await test.run(["notify", test.entry.name, "none"]);
    expect(refused).toMatchObject({ ok: false, run: { agentId: test.entry.agentId },
      error: { code: "backend_capability_unsupported", details: { capability: CHILD_RESULT_POLICY_CAPABILITY } } });
    expect(test.requestBackend.mock.calls.map(([, envelope]) => envelope.operation)).toEqual(["agent_spawn.list"]);
  });
});

describe("dure runs response", () => {
  it("prints a child's whole answer, which its parent's Message only quotes the start of", async () => {
    const test = runsFixture([FINAL_RESPONSE_CAPABILITY]);
    const report = await test.run(["response", test.entry.agentId]);
    expect(report).toMatchObject({ ok: true, run: { agentId: test.entry.agentId },
      answer: { interface: "terminal", response: "Done.\n\nDetails." } });
    expect(formatRunsCommand(report)).toBe("Done.\n\nDetails.");
    const [, read] = test.requestBackend.mock.calls.at(-1);
    expect(read).toMatchObject({ operation: "agent_runtime.final_response.read",
      requiredCapabilities: [FINAL_RESPONSE_CAPABILITY], body: { schemaVersion: 1, agentId: test.entry.agentId } });
  });

  it("says where to look when the child has not finished a turn", async () => {
    const test = runsFixture([FINAL_RESPONSE_CAPABILITY]);
    test.setAnswer({ response: null });
    expect(formatRunsCommand(await test.run(["response", test.entry.name])))
      .toBe(`${test.entry.name} has no finished turn to show yet. Read its terminal with dure read ${test.entry.name}.`);
    test.setAnswer({ interface: "chat" });
    expect(formatRunsCommand(await test.run(["response", test.entry.name])))
      .toContain(`Read its conversation with dure transcript ${test.entry.name}.`);
  });

  it("refuses a malformed answer instead of printing it", async () => {
    const test = runsFixture([FINAL_RESPONSE_CAPABILITY]);
    test.setAnswer({ agentId: "another-agent" });
    const refused = await test.run(["response", test.entry.name]);
    expect(refused).toMatchObject({ ok: false, error: { code: "runs_response_invalid" } });
  });

  it("marks an answer the backend cut", () => {
    expect(formatFinalResponse({ agentId: "agent-1", interface: "chat", response: "Start", truncated: true }))
      .toBe("Start\n\n(The response is longer; this is its first 192 KiB.)");
  });
});

describe("recipient wake policy", () => {
  const capability = "agent_runtime.inbox_wake_policy.v1";
  it("records the batch window with a parentless preview before apply", async () => {
    const requestBackend = spawnBackend();
    const { report } = await collectAgentRun({ ...request(), prompt: PROMPT, notifyBatchMs: 600000,
      backend: capable([capability]), requestBackend });
    expect(report.receipt.state).toBe("succeeded");
    const calls = requestBackend.mock.calls.map(([, envelope]) => envelope);
    expect(calls.map((call) => call.operation)).toEqual(["agent_spawn.preview", "agent_spawn.apply"]);
    expect(calls[0].requiredCapabilities).toContain(capability);
    expect(calls[0].body.notifyBatchMs).toBe(600000);
  });

  it.each([["30s", 30000], ["10m", 600000], ["2h", 7200000], ["off", null]])("sets %s on a parentless lead", async (value, batchMs) => {
    const test = runsFixture([capability]);
    const changed = await test.run(["notify", test.entry.name, "--batch", value]);
    expect(changed).toMatchObject({ ok: true, wakePolicy: { agentId: test.entry.agentId, batchMs } });
    expect(test.requestBackend.mock.calls.at(-1)[1]).toMatchObject({
      operation: "agent_runtime.inbox_wake_policy.put", body: { batchMs }, requiredCapabilities: [capability],
    });
    expect(formatRunsCommand(await test.run(["notify", test.entry.name]))).toContain("batch off");
  });

  it.each(["29s", "121m", "01h", "0s", "1.5h"])("refuses %s", (value) => {
    expect(() => parseRunsOptions(["notify", "lead", "--batch", value])).toThrow(/30s.*2h/);
  });
});

describe("inbox wake policy admission", () => {
  const capability = "agent_runtime.inbox_wake_policy.v1";
  it("pins the timer to the starter with --lead and --no-parent", () => {
    const opts = parseOpts(["--lead", "--no-parent", "--notify-batch", "30s", "read logs"], { run: true });
    expect(opts.lead && opts.noParent).toBe(true);
    expect(runNotifications(opts, undefined)).toEqual({ notify: undefined, notifyBatchMs: 30000 });
    expect(() => runNotifications({ notifyBatch: "off" })).toThrow("--notify-batch");
  });

  it("reports the independent child mode on a child and sends the caller Session on changes", async () => {
    const f = runsFixture([capability, CHILD_RESULT_POLICY_CAPABILITY]);
    f.entry.parent = { sessionId: "parent-session", workspaceId: "desk" };
    expect(formatRunsCommand(await f.run(["notify", f.entry.name]))).toBe(`${f.entry.name}: notify all, batch off`);
    await f.run(["notify", f.entry.name, "--batch", "30s"], { HMUX_SESSION_ID: "self", HMUX_WORKSPACE_ID: "desk" });
    expect(f.requestBackend.mock.calls.at(-1)[1].body.caller).toEqual({ session: { sessionId: "self", workspaceId: "desk" } });
  });

  it.each([{ DURE_AGENT_ID: "worker" }, { HMUX_SESSION_ID: "no-workspace" }])("never writes a policy as a different or unresolved caller", async (environment) => {
    const f = runsFixture([capability]);
    expect(await f.run(["notify", f.entry.name, "--batch", "2h"], environment)).toMatchObject({ ok: false, error: { code: "not_the_agent" } });
    expect(f.requestBackend.mock.calls.map(([, r]) => r.operation)).toEqual(["agent_spawn.list"]);
  });

  it("translates a terminal-only refusal into one sentence", async () => {
    const f = runsFixture([capability]);
    const request = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, envelope) => {
      if (envelope.operation.endsWith("wake_policy.put")) throw new BackendTransportError("backend_transport_remote_error",
        { details: { code: "agent_runtime_wake_without_inbox", disposition: "terminal" } });
      return request(profile, envelope);
    });
    const result = await f.run(["notify", f.entry.name, "--batch", "2h"]);
    expect(result.error.message).toBe("--batch needs a durable inbox because Dure can only type into this terminal.");
  });
});

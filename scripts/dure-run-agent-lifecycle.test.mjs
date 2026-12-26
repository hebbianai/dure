import { describe, expect, it, vi } from "vitest";
import { collectAgentRun } from "../cli/lib/agent-run.mjs";
import { AGENT_LIFECYCLE_CAPABILITY } from "../cli/lib/agent-lifecycle.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { collectRunsCommand, formatRunsCommand, parseRunsOptions } from "../cli/lib/runs-command.mjs";
import { canonicalNativeReceipt, request, succeededNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";

const PROMPT = "never serialize this prompt";

const capable = (capabilities) => ({
  profile: { id: "local", transport: { kind: "local" }, expected: { capabilities } },
});

function lifecycleBackend({ putFailure } = {}) {
  let preview;
  const modes = new Map();
  const requestBackend = vi.fn(async (_profile, envelope) => {
    switch (envelope.operation) {
      case "agent_lifecycle.put":
        if (putFailure) throw putFailure;
        modes.set(envelope.body.agentId, {
          mode: envelope.body.mode,
          autoRemoveAfterMergeMs: envelope.body.autoRemoveAfterMergeMs ?? null,
          updatedAtMs: 7,
        });
      // falls through
      case "agent_lifecycle.get": {
        const stored = modes.get(envelope.body.agentId);
        return {
          result: {
            schemaVersion: 1,
            agentId: envelope.body.agentId,
            mode: stored?.mode ?? "persistent",
            autoRemoveAfterMergeMs: stored?.autoRemoveAfterMergeMs ?? null,
            updatedAtMs: stored?.updatedAtMs ?? null,
          },
        };
      }
      default:
        break;
    }
    if (envelope.operation === "agent_spawn.preview") preview = canonicalNativeReceipt(envelope.body);
    const completed = succeededNativeReceipt();
    completed.plan = preview.plan;
    return {
      backend: {
        id: "fixture",
        generation: "fixture-1",
        protocol: { major: 1, minor: 0 },
        capabilities: ["agent_spawn.preview.v2", "agent_spawn.apply"],
        observedAtMs: Date.now(),
      },
      result: { schemaVersion: 1, receipt: envelope.operation === "agent_spawn.preview" ? preview : completed },
    };
  });
  return requestBackend;
}

const operations = (requestBackend) => requestBackend.mock.calls.map(([, envelope]) => envelope.operation);

describe("dure run --ephemeral", () => {
  it("records ephemeral lifecycle before the Run starts", async () => {
    const requestBackend = lifecycleBackend();
    const { report } = await collectAgentRun({
      ...request(),
      prompt: PROMPT,
      ephemeral: true,
      backend: capable([AGENT_LIFECYCLE_CAPABILITY]),
      requestBackend,
    });
    expect(report.receipt.state).toBe("succeeded");
    const calls = requestBackend.mock.calls.map(([, envelope]) => envelope);
    expect(operations(requestBackend)).toEqual(["agent_spawn.preview", "agent_lifecycle.put", "agent_spawn.apply"]);
    expect(calls[1]).toMatchObject({
      requiredCapabilities: [AGENT_LIFECYCLE_CAPABILITY],
      body: { schemaVersion: 1, agentId: report.receipt.plan.agentId, mode: "ephemeral" },
    });
  });

  it("refuses before planning when the backend does not support agent_lifecycle.v1", async () => {
    const requestBackend = lifecycleBackend();
    const { report } = await collectAgentRun({
      ...request(),
      prompt: PROMPT,
      ephemeral: true,
      backend: capable([]),
      requestBackend,
    });
    expect(report.error).toMatchObject({
      code: "backend_capability_unsupported",
      details: { capability: AGENT_LIFECYCLE_CAPABILITY },
    });
    expect(requestBackend).not.toHaveBeenCalled();
  });

  it("does not apply the Run if recording lifecycle fails", async () => {
    const requestBackend = lifecycleBackend({
      putFailure: new BackendTransportError("backend_transport_remote_error", {
        details: { code: "agent_lifecycle_store_failed", disposition: "retry_same" },
      }),
    });
    const { report } = await collectAgentRun({
      ...request(),
      prompt: PROMPT,
      ephemeral: true,
      backend: capable([AGENT_LIFECYCLE_CAPABILITY]),
      requestBackend,
    });
    expect(report.error.message).toContain("did not record its agent lifecycle");
    expect(report.error.message).toContain("same --idempotency-key");
    expect(operations(requestBackend)).not.toContain("agent_spawn.apply");
  });
});

describe("dure runs lifecycle", () => {
  function runsFixture(capabilities, backendOptions) {
    const receipt = succeededNativeReceipt();
    const plan = receipt.plan;
    const entry = {
      operationId: receipt.operationId,
      agentId: plan.agentId,
      name: plan.request.agentName,
      providerId: plan.request.providerId,
      workspaceId: plan.workspaceId,
      projectId: plan.authority.projectId,
      launchState: receipt.state,
      createdAtMs: receipt.createdAtMs,
      updatedAtMs: receipt.updatedAtMs,
    };
    const backend = lifecycleBackend(backendOptions);
    const requestBackend = vi.fn(async (profile, envelope) =>
      envelope.operation === "agent_spawn.list"
        ? { result: { schemaVersion: 1, runs: [entry], nextCursor: null } }
        : backend(profile, envelope),
    );
    const run = (args) =>
      collectRunsCommand({
        opts: parseRunsOptions(args),
        resolveBackend: async () => capable(capabilities),
        requestBackend,
      });
    return { entry, requestBackend, run };
  }

  it("reads default persistent lifecycle and switches between ephemeral and persistent", async () => {
    const test = runsFixture([AGENT_LIFECYCLE_CAPABILITY]);
    const initial = await test.run(["lifecycle", test.entry.name]);
    expect(initial).toMatchObject({
      ok: true,
      action: "lifecycle",
      lifecycle: { mode: "persistent", autoRemoveAfterMergeMs: null, updatedAtMs: null },
    });
    expect(formatRunsCommand(initial)).toBe(`${test.entry.name}: lifecycle persistent (kept until removed)`);

    const ephemeral = await test.run(["lifecycle", test.entry.name, "ephemeral"]);
    expect(ephemeral.lifecycle).toMatchObject({
      agentId: test.entry.agentId,
      mode: "ephemeral",
      updatedAtMs: 7,
    });
    expect(formatRunsCommand(ephemeral)).toBe(
      `${test.entry.name}: lifecycle ephemeral (auto-removes 30m after all PRs merge when idle)`,
    );

    const persistent = await test.run(["lifecycle", test.entry.name, "persistent"]);
    expect(persistent.lifecycle.mode).toBe("persistent");
  });

  it("refuses unknown lifecycle mode before calling the backend", async () => {
    const test = runsFixture([AGENT_LIFECYCLE_CAPABILITY]);
    const invalid = await test.run(["lifecycle", test.entry.name, "temporary"]);
    expect(invalid.error.code).toBe("runs_request_invalid");
    expect(test.requestBackend).not.toHaveBeenCalled();
  });

  it("refuses cleanly on an older backend without agent_lifecycle.v1", async () => {
    const test = runsFixture([]);
    const refused = await test.run(["lifecycle", test.entry.name, "ephemeral"]);
    expect(refused.error).toMatchObject({
      code: "backend_capability_unsupported",
      details: { capability: AGENT_LIFECYCLE_CAPABILITY },
    });
    expect(operations(test.requestBackend)).not.toContain("agent_lifecycle.put");
  });
});

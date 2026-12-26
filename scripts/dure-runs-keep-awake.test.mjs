import { describe, expect, it, vi } from "vitest";
import { KEEP_AWAKE_CAPABILITY } from "../cli/lib/keep-awake.mjs";
import { collectRunsCommand, formatRunsCommand, parseRunsOptions } from "../cli/lib/runs-command.mjs";
import { succeededNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";

function fixture({ capabilities = [KEEP_AWAKE_CAPABILITY], answer = (envelope, kept) => ({ keepAwake: kept }) } = {}) {
  const receipt = succeededNativeReceipt();
  const plan = receipt.plan;
  const entry = { operationId: receipt.operationId, agentId: plan.agentId, name: plan.request.agentName,
    providerId: plan.request.providerId, workspaceId: plan.workspaceId, projectId: plan.authority.projectId,
    launchState: receipt.state, createdAtMs: receipt.createdAtMs, updatedAtMs: receipt.updatedAtMs };
  let kept = false;
  const requestBackend = vi.fn(async (_profile, envelope) => {
    if (envelope.operation === "agent_spawn.list") return { result: { schemaVersion: 1, runs: [entry], nextCursor: null } };
    if (envelope.operation === "agent_runtime.keep_awake.set") kept = envelope.body.keepAwake;
    return { result: { schemaVersion: 1, agentId: envelope.body.agentId, ...answer(envelope, kept) } };
  });
  const run = (args) => collectRunsCommand({ opts: parseRunsOptions(args), requestBackend,
    resolveBackend: async () => ({ profile: { id: "local", expected: { capabilities } }, transportOptions: {} }) });
  return { entry, requestBackend, run };
}

describe("dure runs keep-awake", () => {
  it("shows and sets whether one Agent stays awake", async () => {
    const test = fixture();
    const { agentId, name } = test.entry;
    expect(formatRunsCommand(await test.run(["keep-awake", name])))
      .toBe(`${name}: keep awake off (it rests when its backend rests idle agents)`);
    const on = await test.run(["keep-awake", name, "on"]);
    expect(on).toMatchObject({ ok: true, action: "keep-awake", keepAwake: true });
    expect(formatRunsCommand(on)).toBe(`${name}: keep awake on (it never rests, however long it is idle)`);
    expect(test.requestBackend.mock.calls.at(-1)[1]).toMatchObject({ operation: "agent_runtime.keep_awake.set",
      requiredCapabilities: [KEEP_AWAKE_CAPABILITY], body: { schemaVersion: 1, agentId, keepAwake: true } });
    expect((await test.run(["keep-awake", name])).keepAwake).toBe(true);
    expect((await test.run(["keep-awake", name, "off"])).keepAwake).toBe(false);
  });

  it("asks a backend from before for nothing, and takes no other word", async () => {
    const old = fixture({ capabilities: [] });
    expect((await old.run(["keep-awake", old.entry.name, "on"])).error).toMatchObject({
      code: "backend_capability_unsupported", details: { capability: KEEP_AWAKE_CAPABILITY } });
    expect(old.requestBackend.mock.calls.map(([, envelope]) => envelope.operation)).not.toContain("agent_runtime.keep_awake.set");
    const test = fixture();
    expect((await test.run(["keep-awake", test.entry.name, "never"])).error.code).toBe("runs_request_invalid");
  });

  it("does not claim a change the backend didn't confirm", async () => {
    const test = fixture({ answer: () => ({ keepAwake: false }) });
    expect((await test.run(["keep-awake", test.entry.name, "on"])).ok).toBe(false);
  });
});

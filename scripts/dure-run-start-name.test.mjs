import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { collectAgentRun } from "../cli/lib/agent-run.mjs";
import { canonicalNativeReceipt, request, succeededNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";

// The backend takes a Run's parent for the one who named it. A person who
// started it with --parent named it, so the name is theirs to change (#3745).
const PARENT = { session: { sessionId: "session-lead", workspaceId: "workspace-lead" } };

function fixture({ capabilities = ["agent_name.v1"], refuses = false } = {}) {
  let preview;
  const renames = [];
  const requestBackend = vi.fn(async (_profile, envelope) => {
    const backend = { id: "fixture", generation: "fixture-1", protocol: { major: 1, minor: 0 },
      capabilities: ["agent_spawn.preview.v2", "agent_spawn.apply"], observedAtMs: Date.now() };
    if (envelope.operation === "agent_name.set") {
      renames.push(envelope.body);
      if (refuses) throw Object.assign(new Error("lost"), { code: "backend_transport_remote_error" });
      return { backend, result: { schemaVersion: 1, name: envelope.body.name, changed: false } };
    }
    if (envelope.operation === "agent_spawn.preview") preview = canonicalNativeReceipt(envelope.body);
    const receipt = envelope.operation === "agent_spawn.preview" ? preview
      : { ...succeededNativeReceipt(), plan: preview.plan };
    return { backend, result: { schemaVersion: 1, receipt } };
  });
  const profile = { id: "local", transport: { kind: "local" }, expected: { capabilities } };
  return { renames, requestBackend, backend: { profile, transportOptions: {} } };
}

async function run({ renames, ...target }, options) {
  const warn = vi.fn();
  const { report } = await collectAgentRun({ ...request(), prompt: "Fix it", ...target, parent: PARENT,
    agentNameSupplied: true, parentSource: "explicit", warn, ...options });
  expect(report.receipt?.state, JSON.stringify(report)).toBe("succeeded");
  return { renames, said: warn.mock.calls.flat().join(""), agentId: report.receipt.plan.agentId,
    name: report.receipt.plan.request.agentName };
}

beforeEach(() => {
  for (const name of ["HMUX_SESSION_ID", "HMUX_WORKSPACE_ID", "DURE_AGENT_ID"]) vi.stubEnv(name, undefined);
});
afterEach(() => vi.unstubAllEnvs());

it("keeps the name a person gives with --parent theirs", async () => {
  const { renames, said, agentId, name } = await run(fixture());
  expect(renames).toEqual([{ schemaVersion: 1, agentId, name }]);
  expect(said).toBe("");
});

it("says so when an agent gives it, for the backend to look up", async () => {
  vi.stubEnv("HMUX_SESSION_ID", "session-lead");
  vi.stubEnv("HMUX_WORKSPACE_ID", "workspace-lead");
  const { renames } = await run(fixture());
  expect(renames).toMatchObject([{ caller: PARENT }]);
});

it("asks nothing for a made-up name, a parent nobody named, or an older backend", async () => {
  expect((await run(fixture(), { agentNameSupplied: false })).renames).toEqual([]);
  expect((await run(fixture(), { parentSource: "caller_session" })).renames).toEqual([]);
  expect((await run(fixture({ capabilities: [] }))).renames).toEqual([]);
});

it("reports the started Run and the command that keeps the name when the backend can't say", async () => {
  const { said, agentId, name } = await run(fixture({ refuses: true }));
  expect(said).toContain("The agent started");
  expect(said).toContain(`runs rename ${agentId} ${name}`);
});

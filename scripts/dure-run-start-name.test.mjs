import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { collectAgentRun } from "../cli/lib/agent-run.mjs";
import { canonicalNativeReceipt, request, succeededNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";

// The backend takes a Run's parent for the one who named it. A person who starts
// it with --parent named it, so the plan records the name as theirs (#3745).
const PARENT = { session: { sessionId: "session-lead", workspaceId: "workspace-lead" } };

function fixture({ capabilities = ["agent_name.v1"], refuses = false, transport = { kind: "local" } } = {}) {
  let preview;
  const renames = [];
  const order = [];
  const requestBackend = vi.fn(async (_profile, envelope) => {
    const backend = { id: "fixture", generation: "fixture-1", protocol: { major: 1, minor: 0 },
      capabilities: ["agent_spawn.preview.v2", "agent_spawn.apply"], observedAtMs: Date.now() };
    order.push(envelope.operation);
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
  const profile = { id: "local", transport, expected: { capabilities } };
  return { renames, order, requestBackend, backend: { profile, transportOptions: {} } };
}

async function run({ renames, order, ...target }, options) {
  const { report } = await collectAgentRun({ ...request(), prompt: "never serialize this prompt", ...target, parent: PARENT,
    agentNameSupplied: true, parentSource: "explicit", ...options });
  expect(report.receipt?.state, JSON.stringify(report)).toBe("succeeded");
  return { renames, order, agentId: report.receipt.plan.agentId,
    name: report.receipt.plan.request.agentName };
}

beforeEach(() => {
  for (const name of ["HMUX_SESSION_ID", "HMUX_WORKSPACE_ID", "DURE_AGENT_ID"]) vi.stubEnv(name, undefined);
});
afterEach(() => vi.unstubAllEnvs());

it("records the name a person gives with --parent as theirs before the start", async () => {
  const { renames, order, agentId, name } = await run(fixture());
  expect(renames).toEqual([{ schemaVersion: 1, agentId, name, initial: true }]);
  expect(order).toEqual(["agent_spawn.preview", "agent_name.set", "agent_spawn.apply"]);
});

it("lets the backend look up an agent that gives it, and never calls one a person on a server", async () => {
  vi.stubEnv("HMUX_SESSION_ID", "session-lead");
  vi.stubEnv("HMUX_WORKSPACE_ID", "workspace-lead");
  expect((await run(fixture())).renames).toMatchObject([{ caller: PARENT }]);
  const server = { kind: "ssh", host: "dev.example.test", port: 22, user: "dev" };
  expect((await run(fixture({ transport: server }))).renames).toEqual([]);
});

it("asks nothing for a made-up name, a parent nobody named, or an older backend", async () => {
  expect((await run(fixture(), { agentNameSupplied: false })).renames).toEqual([]);
  expect((await run(fixture(), { parentSource: "caller_session" })).renames).toEqual([]);
  expect((await run(fixture({ capabilities: [] }))).renames).toEqual([]);
});

it("starts the Run also when the backend can't record it", async () => {
  expect((await run(fixture({ refuses: true }))).renames).toHaveLength(1);
});

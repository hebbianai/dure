import { describe, expect, it, vi } from "vitest";
import { collectAgentRun } from "../cli/lib/agent-run.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { HOST_CHECK_CAPABILITY, readHostWarnings } from "../cli/lib/run-host-check.mjs";
import { canonicalNativeReceipt, request, succeededNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";

// The fixture receipts carry this prompt's digest.
const PROMPT = "never serialize this prompt";

/** Runs `dure run` on a backend whose host check answers `check(operationId)`,
 * and records its requests and warnings in the order they happen. */
async function run(check, { capabilities = [HOST_CHECK_CAPABILITY], ...options } = {}) {
  const order = [];
  let preview;
  const requestBackend = vi.fn(async (_profile, envelope) => {
    order.push(envelope.operation);
    if (envelope.operation === "agent_spawn.host_check") {
      expect(envelope).toMatchObject({ requiredCapabilities: [HOST_CHECK_CAPABILITY],
        body: { schemaVersion: 1, operationId: preview.operationId } });
      return { result: check(envelope.body.operationId) };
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
  const { report } = await collectAgentRun({ ...request(), providerId: "codex", prompt: PROMPT, requestBackend,
    backend: { profile: { id: "local", transport: { kind: "local" }, expected: { capabilities } } },
    warn: (text) => order.push(text), ...options });
  expect(report.receipt?.state, JSON.stringify(report)).toBe("succeeded");
  return { report, order };
}

const answer = (...warnings) => (operationId) => ({ schemaVersion: 1, operationId, warnings });
const UNWARNED = ["agent_spawn.preview", "agent_spawn.host_check", "agent_spawn.apply"];

describe("dure run on a host that keeps its agent from working", () => {
  it("warns before the Run starts that Codex's sandbox can't, and reports it", async () => {
    const { report, order } = await run(answer("codex_sandbox_unavailable"));
    expect(order).toEqual(["agent_spawn.preview", "agent_spawn.host_check",
      expect.stringContaining("Codex can't start its sandbox on the execution host"), "agent_spawn.apply"]);
    expect(report.hostWarnings).toEqual([{ code: "codex_sandbox_unavailable", message: order[2].trimEnd() }]);
  });

  it.each([
    ["finds nothing", answer()],
    ["names what only a newer CLI explains", answer("some_later_warning")],
    ["answers for another Run", () => answer("codex_sandbox_unavailable")("spawn-other")],
    ["fails", () => { throw new BackendTransportError("backend_transport_timeout"); }],
  ])("starts the Run without a warning when the check %s", async (_case, check) => {
    const { report, order } = await run(check);
    expect(order).toEqual(UNWARNED);
    expect(report).not.toHaveProperty("hostWarnings");
  });

  it("starts the Run unasked on a backend without the check", async () => {
    const { order } = await run(answer("codex_sandbox_unavailable"), { capabilities: [] });
    expect(order).toEqual(["agent_spawn.preview", "agent_spawn.apply"]);
  });

  it("asks nothing for a provider no warning is about", async () => {
    const requestBackend = vi.fn();
    const receipt = canonicalNativeReceipt(request({ providerId: "claude" }));
    const backend = { profile: { expected: { capabilities: [HOST_CHECK_CAPABILITY] } } };
    expect(await readHostWarnings({ backend, requestBackend, receipt })).toEqual([]);
    expect(requestBackend).not.toHaveBeenCalled();
  });
});

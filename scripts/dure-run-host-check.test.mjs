import { describe, expect, it, vi } from "vitest";
import { collectAgentRun } from "../cli/lib/agent-run.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { HOST_CHECK_CAPABILITY, readHostWarnings } from "../cli/lib/run-host-check.mjs";
import { canonicalNativeReceipt, request, succeededNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";

// The fixture receipts carry this prompt's digest.
const PROMPT = "never serialize this prompt";

/** Runs `dure run` on a backend whose host check answers `check(operationId)`,
 * and records its requests and warnings in the order they happen. */
async function run(check, { capabilities = [HOST_CHECK_CAPABILITY], transport = { kind: "local" }, ...options } = {}) {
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
    completed.completed[1].inputs.provider_id = preview.plan.request.providerId;
    completed.completed[1].evidence.session.providerId = preview.plan.request.providerId;
    return {
      backend: { id: "fixture", generation: "fixture-1", protocol: { major: 1, minor: 0 },
        capabilities: ["agent_spawn.preview.v2", "agent_spawn.apply"], observedAtMs: Date.now() },
      result: { schemaVersion: 1, receipt: envelope.operation === "agent_spawn.preview" ? preview : completed },
    };
  });
  const { report } = await collectAgentRun({ ...request(), providerId: "codex", prompt: PROMPT, requestBackend,
    backend: { profile: { id: "local", transport, expected: { capabilities } } },
    warn: (text) => order.push(text), ...options });
  expect(report.receipt?.state, JSON.stringify(report)).toBe("succeeded");
  return { report, order };
}

const answer = (...warnings) => (operationId) => ({ schemaVersion: 1, operationId, warnings });
const NO_SANDBOX = { code: "codex_sandbox_unavailable", cause: "bubblewrap_missing" };
const UNWARNED = ["agent_spawn.preview", "agent_spawn.host_check", "agent_spawn.apply"];

describe("dure run on a host that keeps its agent from working", () => {
  it("tells the person about a missing Gemini extension once without giving an agent a command", async () => {
    const { report, order } = await run(answer({ code: "gemini_extension_missing" }), { providerId: "gemini" });
    const message = "Dure doesn't see this Gemini agent's turns or approvals yet. The person installs Dure's extension from the agent's line in Work.";
    expect(order).toEqual([...UNWARNED, message + "\n"]);
    expect(order.filter((line) => line.endsWith("\n"))).toEqual([message + "\n"]);
    expect(report.hostWarnings).toEqual([{ code: "gemini_extension_missing", message }]);
  });

  it("starts Gemini even if reading the parallel advisory rejects", async () => {
    const unreadable = { get code() { throw new Error("unreadable warning"); } };
    const { report, order } = await run(answer(unreadable), { providerId: "gemini" });
    expect(order).toEqual(UNWARNED);
    expect(report).not.toHaveProperty("hostWarnings");
  });

  it("emits a Gemini account-limit warning before apply and keeps it when apply fails, while only the extension line waits", async () => {
    const order = [];
    let releaseHostCheck;
    const hostCheckDone = new Promise((resolve) => { releaseHostCheck = resolve; });
    const capabilities = ["agent_spawn.start.v1", "account_recovery.boundary.v1", "agent_spawn.account_choice.v1", HOST_CHECK_CAPABILITY];
    const source = { kind: "credential_reference", reference_id: "acct-a", credential_generation: "gen-1" };
    const chosen = { kind: "credential_reference", reference_id: "acct-b", credential_generation: "gen-2" };
    const limit = { window: "5h", resetsAtMs: Date.now() + 3600_000 };
    const runGemini = async (applyFails) => {
      order.length = 0;
      const requestBackend = vi.fn(async (_profile, envelope) => {
        order.push(envelope.operation);
        if (envelope.operation === "agent_spawn.host_check") {
          await hostCheckDone;
          return { result: { schemaVersion: 1, operationId: envelope.body.operationId,
            warnings: [{ code: "gemini_extension_missing" }, { code: "parent_account" }] } };
        }
        const receipt = envelope.body.prepareOnly ? canonicalNativeReceipt() : succeededNativeReceipt();
        receipt.plan.request.providerId = "gemini";
        receipt.plan.request.parentAgent = { agentId: "lead" };
        receipt.plan.request.executionProfile = envelope.body.prepareOnly ? chosen : envelope.body.executionProfile;
        if (!envelope.body.prepareOnly) {
          if (applyFails) {
            return {
              backend: { id: "fixture", generation: "fixture-1", protocol: { major: 1, minor: 0 }, capabilities, observedAtMs: Date.now() },
              result: { schemaVersion: 1, receipt: { ...receipt, state: "failed" }, place: { kind: "project", path: "/repo" }, conversation: null },
            };
          }
          receipt.completed[1].inputs.provider_id = "gemini";
          receipt.completed[1].evidence.session.providerId = "gemini";
        }
        return {
          backend: { id: "fixture", generation: "fixture-1", protocol: { major: 1, minor: 0 }, capabilities, observedAtMs: Date.now() },
          result: { schemaVersion: 1, receipt, place: { kind: "project", path: "/repo" }, conversation: null,
            ...(envelope.body.prepareOnly ? { accountNotice: { reason: "limit", limit } } : {}) },
        };
      });
      return collectAgentRun({ ...request({ providerId: "gemini" }), parent: { agentId: "lead" }, newAgent: true, appSelected: true,
        executionProfile: source, prompt: PROMPT, requestBackend,
        backend: { profile: { id: "local", transport: { kind: "local" }, expected: { capabilities } } },
        warn: (text) => order.push(text) });
    };
    releaseHostCheck();
    const failed = await runGemini(true);
    expect(failed.report.receipt.state).toBe("failed");
    expect(failed.report.hostWarnings.map(({ code }) => code)).toEqual(["account_at_limit"]);
    expect(order.findIndex((entry) => entry.includes("acct-a is at its 5-hour limit"))).toBeLessThan(
      order.lastIndexOf("agent_spawn.start"),
    );

    const succeeded = await runGemini(false);
    expect(succeeded.report.receipt.state).toBe("succeeded");
    expect(succeeded.report.hostWarnings.map(({ code }) => code)).toEqual(["account_at_limit", "gemini_extension_missing"]);
    const applyIndex = order.lastIndexOf("agent_spawn.start");
    expect(order.findIndex((entry) => entry.includes("acct-a is at its 5-hour limit"))).toBeLessThan(applyIndex);
    expect(order.findIndex((entry) => entry.includes("Dure doesn't see this Gemini agent's turns"))).toBeGreaterThan(applyIndex);
  });

  it("warns before the Run starts that Codex's sandbox can't, and reports it", async () => {
    const { report, order } = await run(answer(NO_SANDBOX));
    expect(order).toEqual(["agent_spawn.preview", "agent_spawn.host_check",
      expect.stringMatching(/^Codex can't start its sandbox on this computer: bubblewrap .* isn't installed there\. /),
      "agent_spawn.apply"]);
    expect(report.hostWarnings).toEqual([{ ...NO_SANDBOX, message: order[2].trimEnd() }]);
  });

  it.each([
    ["bubblewrap_refused", "Codex can't start its sandbox on build.example: the host doesn't let bubblewrap (bwrap) create one. "],
    ["some_later_cause", "Codex can't start its sandbox on build.example. "],
  ])("names a server and the cause it knows of %s", async (cause, start) => {
    const { report } = await run(answer({ ...NO_SANDBOX, cause }), { transport: { kind: "ssh", host: "build.example" } });
    expect(report.hostWarnings[0].message.startsWith(`${start}Until that's fixed`)).toBe(true);
  });

  it("says that an agent's Claude works without Code Mode, and where a person agrees to it", async () => {
    const receipt = canonicalNativeReceipt(request({ providerId: "claude" }));
    receipt.plan.request.parentAgent = { agentId: "lead" };
    const backend = { profile: { id: "local", transport: { kind: "local" }, expected: { capabilities: [HOST_CHECK_CAPABILITY] } } };
    const requestBackend = async () => ({ result: answer({ code: "code_mode_not_agreed" })(receipt.operationId) });
    const [warning, ...others] = await readHostWarnings({ backend, requestBackend, receipt });
    expect(others).toEqual([]);
    expect(warning.code).toBe("code_mode_not_agreed");
    expect(warning.message).toMatch(/^This agent works without Code Mode, because its Claude account on this computer hasn't agreed to it\. /);
    expect(warning.message).toMatch(/a person starts a Claude terminal agent on it in the Dure app and answers Yes there\.$/);
  });

  it("asks about a Claude agent a script starts as about a start nobody attends", async () => {
    const receipt = canonicalNativeReceipt(request({ providerId: "claude" }));
    const backend = { profile: { id: "local", transport: { kind: "local" }, expected: { capabilities: [HOST_CHECK_CAPABILITY] } } };
    const requestBackend = vi.fn(async () => ({ result: answer({ code: "code_mode_not_agreed" })(receipt.operationId) }));
    const warnings = await readHostWarnings({ backend, requestBackend, receipt, unattended: true });
    expect(warnings.map(({ code }) => code)).toEqual(["code_mode_not_agreed"]);
    expect(requestBackend.mock.calls[0][1]).toMatchObject({ body: { unattended: true },
      requiredCapabilities: [HOST_CHECK_CAPABILITY, "agent_spawn.unattended.v1"] });
  });

  it.each([
    ["finds nothing", answer()],
    ["names what only a newer CLI explains", answer({ code: "some_later_warning" })],
    ["answers for another Run", () => answer(NO_SANDBOX)("spawn-other")],
    ["fails", () => { throw new BackendTransportError("backend_transport_timeout"); }],
  ])("starts the Run without a warning when the check %s", async (_case, check) => {
    const { report, order } = await run(check);
    expect(order).toEqual(UNWARNED);
    expect(report).not.toHaveProperty("hostWarnings");
  });

  it("starts the Run unasked on a backend without the check", async () => {
    const { order } = await run(answer(NO_SANDBOX), { capabilities: [] });
    expect(order).toEqual(["agent_spawn.preview", "agent_spawn.apply"]);
  });

  it.each([
    ["a provider no warning is about", "opencode", { agentId: "lead" }],
    ["a Claude agent a person starts", "claude", undefined],
  ])("asks nothing for %s", async (_case, providerId, parentAgent) => {
    const requestBackend = vi.fn();
    const receipt = canonicalNativeReceipt(request({ providerId }));
    receipt.plan.request.parentAgent = parentAgent;
    const backend = { profile: { expected: { capabilities: [HOST_CHECK_CAPABILITY] } } };
    expect(await readHostWarnings({ backend, requestBackend, receipt })).toEqual([]);
    expect(requestBackend).not.toHaveBeenCalled();
  });
});

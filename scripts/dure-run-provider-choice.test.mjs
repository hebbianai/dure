import { describe, expect, it, vi } from "vitest";
import { enqueueAgentRun, enqueueAgentRunWhenMemoryShort, formatQueueWaitReason, maybeQueueAgentRun } from "../cli/lib/run-queue.mjs";
import { canonicalNativeReceipt, request, succeededNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";
import { collectAgentRun, resolveAgentRunAccount } from "../cli/lib/agent-run.mjs";
import { PROVIDER_CHOICE, providerRefusal, validProviderNotice } from "../cli/lib/contracts/launch-provider.mjs";
import { validAutomaticSelection } from "../cli/lib/contracts/provider-launch-selection.mjs";
import { BackendTransportError, remoteRefusalDetails } from "../cli/lib/backend-transport-error.mjs";
import { spawnFailureDetail } from "../cli/lib/agent-spawn-refusals.mjs";
import { parseOpts } from "../cli/lib/cli-options.mjs";
import { cloudRunProblem } from "../cli/lib/agent-start-query.mjs";
import { CHOOSE_PLACE, CLOUD_CHOICE } from "../cli/lib/contracts/start-place.mjs";
import { placeForRun } from "../cli/lib/run-place.mjs";
import { runUsageProblem } from "../cli/lib/run-usage.mjs";
import { RUN_HELP } from "../cli/lib/agent-run-help.mjs";

const profile = { kind: "credential_reference", reference_id: "work", credential_generation: "gen-1" };
const skipped = { providerId: "claude", reason: "unconfirmed", executionProfile: { kind: "provider_default" } };
const room = { reason: "room", leftPercent: 64, window: "weekly", accountName: "Work" };
const start = "agent_spawn.start.v1";

async function run({ capabilities = [start, PROVIDER_CHOICE], notice = room, change, options = {}, lost, target, checks = 0 } = {}) {
  const warn = vi.fn();
  const calls = [];
  const requestBackend = async (_, { operation, body, requiredCapabilities }) => {
    calls.push({ operation, body, requiredCapabilities });
    if (body.prepareOnly && calls.length <= checks) {
      throw new BackendTransportError("backend_transport_remote_error", {
        details: { code: "agent_spawn_provider_checking", disposition: "retry_same" },
      });
    }
    if (lost && !body.prepareOnly) throw new Error("connection lost");
    const receipt = body.prepareOnly ? canonicalNativeReceipt() : succeededNativeReceipt();
    const { plan } = receipt;
    const permissionOverride = body.permissionOverride;
    plan.providerLaunchDefaults.permissionOverride = permissionOverride;
    plan.request.agentNameSupplied = true;
    plan.request.executionProfile = profile;
    if (body.model) plan.request.model = body.model;
    if (body.effort) plan.request.effort = body.effort;
    if (body.prepareOnly) change?.(plan);
    else {
      if (body.model) receipt.completed[1].inputs.model = body.model;
      if (body.effort) receipt.completed[1].inputs.effort = body.effort;
    }
    return {
      backend: { id: "fixture", generation: "fixture-1", protocol: { major: 1, minor: 0 }, capabilities, observedAtMs: Date.now() },
      result: { schemaVersion: 1, receipt, place: { kind: "project", path: "/repo" }, conversation: null,
        ...(body.prepareOnly ? { providerNotice: notice } : {}) },
    };
  };
  const { report } = await collectAgentRun({
    ...request({ providerId: "auto" }), newAgent: true, appSelected: true, warn, requestBackend,
    prompt: "never serialize this prompt", ...options,
    backend: target ?? { profile: { id: "remote", transport: { kind: "ssh" }, expected: { capabilities } } },
  });
  return { report, calls, warn };
}

describe("dure run --provider auto", () => {
  it("accepts only the evaluated Gemini group for an automatic Antigravity choice", () => {
    expect(validAutomaticSelection("antigravity", profile, "gemini-model")).toBe(true);
    expect(validAutomaticSelection("antigravity", profile, "gemini-model", "gemini-other")).toBe(false);
    expect(validAutomaticSelection("antigravity", profile, "claude-model", "claude-model")).toBe(false);
    expect(validAutomaticSelection("antigravity", profile, undefined)).toBe(false);
    expect(validAutomaticSelection("antigravity", { kind: "provider_default" }, "gemini-model")).toBe(false);
    expect(validAutomaticSelection("codex", profile, "other")).toBe(false);
  });

  it.each(["grok", "kimi"])("does not apply %s from a host that cannot verify its login", async (provider) => {
    expect(validAutomaticSelection(provider, profile, undefined)).toBe(false);
    const { report, calls } = await run({
      options: { model: "listed-model" },
      change(plan) { plan.request.providerId = provider; },
    });
    expect(report.error).toBeDefined();
    expect(calls).toHaveLength(1);
  });

  it("leaves login selection to the execution host and pins its answer at apply", async () => {
    const requestClient = vi.fn();
    expect(await resolveAgentRunAccount({ providerId: "auto", requestClient,
      descriptor: { capabilities: ["agent.launch_account_v1"] } })).toBeUndefined();
    expect(requestClient).not.toHaveBeenCalled();
    const { report, calls, warn } = await run({ notice: { ...room, leftOut: [skipped] } });
    expect(report.error).toBeUndefined();
    expect(calls).toHaveLength(2);
    expect(calls[0].requiredCapabilities).toContain(PROVIDER_CHOICE);
    expect(calls[0].body).toMatchObject({ providerId: "auto", prepareOnly: true, permissionOverride: "require_approvals" });
    expect(calls[0].body.executionProfile).toBeUndefined();
    expect(calls[0].body.accountChoice).toBeUndefined();
    expect(calls[1].body).toMatchObject({ providerId: "codex", prepareOnly: false, executionProfile: profile,
      idempotencyKey: calls[0].body.idempotencyKey, permissionOverride: "require_approvals" });
    expect(report.providerNotice).toEqual({ ...room, leftOut: [skipped] });
    expect(warn).toHaveBeenCalledOnce();
    expect(warn.mock.calls[0][0]).toContain("codex (Work) on remote, 64% left this week at the last check");
    expect(warn.mock.calls[0][0]).toContain("skipped unconfirmed");
  });

  it.each([["5h", " in this 5-hour window"], ["usage", ""]])(
    "qualifies a %s reading without inferring its time from the reset", async (window, when) => {
      const { warn } = await run({ notice: { ...room, window, resetsAtMs: Date.now() + 60_000 } });
      expect(warn.mock.calls[0][0]).toContain(`64% left${when} at the last check`);
    },
  );

  it("makes no usage claim when only one login remains", async () => {
    const { warn } = await run({ notice: { reason: "only_login" } });
    expect(warn.mock.calls[0][0]).toContain("only available account");
    expect(warn.mock.calls[0][0]).not.toMatch(/%|last check/);
  });

  it("keeps an explicit Auto start on the selected computer even on a host with repository cloud choices", async () => {
    const opts = parseOpts(["--provider", "auto", "Do it"], { run: true });
    const backend = { profile: { expected: { capabilities: [CHOOSE_PLACE, CLOUD_CHOICE, PROVIDER_CHOICE] } } };
    const requestBackend = vi.fn();
    expect(await placeForRun(opts, { backend, providerId: opts.provider, requestBackend })).toBeUndefined();
    expect(requestBackend).not.toHaveBeenCalled();
  });

  it.each([
    [{ kind: "local" }, "this computer"],
    [{ kind: "ssh", host: "build.example.test" }, "build.example.test"],
  ])("starts once on %s with a single explanation when cloud is only a preference", async (transport, host) => {
    const opts = parseOpts(["--provider", "auto", "--cloud-if-possible", "Do it"], { run: true });
    expect(cloudRunProblem(opts.provider, opts)).toBeUndefined();
    const capabilities = [start, PROVIDER_CHOICE, CHOOSE_PLACE];
    const target = { profile: { id: "fixture", transport, expected: { capabilities } } };
    const requestBackend = vi.fn();
    const placeChoice = await placeForRun(opts, { backend: target, providerId: opts.provider, requestBackend });
    expect(placeChoice.destination.kind).toBe("here");
    expect(requestBackend).not.toHaveBeenCalled();
    const { report, calls, warn } = await run({ target, capabilities, options: { placeChoice } });
    expect(report.receipt.state).toBe("succeeded");
    expect(calls.map(({ body }) => [body.providerId, body.prepareOnly])).toEqual([["auto", true], ["codex", false]]);
    expect(warn).toHaveBeenCalledOnce();
    const line = warn.mock.calls[0][0];
    expect(line).toContain("codex (Work) on " + host);
    expect(line).toContain("Cloud currently requires a named provider.");
    expect(line.trim().split("\n")).toHaveLength(1);
    expect(report.hostWarnings).toMatchObject([{ code: "place_chosen", cause: "here", message: line.trim() }]);
  });

  it("keeps the missing result route warning alongside the Auto receipt on a server", async () => {
    const placeChoice = { destination: { kind: "here" } };
    const { report, calls, warn } = await run({ options: { placeChoice, parentSource: "unlinked_agent" } });
    expect(calls.map(({ body }) => [body.providerId, body.prepareOnly])).toEqual([["auto", true], ["codex", false]]);
    expect(report.hostWarnings).toMatchObject([
      { code: "place_chosen", cause: "here", message: expect.stringContaining("codex (Work) on remote") },
      { code: "run_parent_unreachable", cause: "no_parent", message: expect.stringContaining("dure wait") },
    ]);
    expect(warn.mock.calls.map(([line]) => line.trim())).toEqual([
      report.hostWarnings[1].message, report.hostWarnings[0].message,
    ]);
  });

  it("rejects explicit cloud with Auto before preparation", async () => {
    const opts = parseOpts(["--provider", "auto", "--cloud", "Do it"], { run: true });
    expect(cloudRunProblem(opts.provider, opts)).toMatch(/--cloud/);
    const { calls, report } = await run({ options: { worktree: { kind: "cloud" } } });
    expect(report.error).toBeDefined();
    expect(calls).toEqual([]);
  });

  it("keeps the unattended start contract through Auto preparation and apply", async () => {
    const unattended = "agent_spawn.unattended.v1";
    const { calls, report } = await run({
      capabilities: [start, PROVIDER_CHOICE, unattended], options: { unattended: true },
    });
    expect(report.error).toBeUndefined();
    expect(calls).toHaveLength(2);
    for (const { requiredCapabilities, body } of calls) {
      expect(requiredCapabilities).toContain(unattended);
      expect(body.unattended).toBe(true);
    }
  });

  it("validates the approval mode before leaving provider support to the host", () => {
    const problem = (opts) => runUsageProblem({ provider: "auto", ...opts },
      { prompt: "task", mergePolicies: [], sendDeliveries: [], notifyModes: [] });
    expect(problem({ permissionOverride: "require_approvals" })).toBeNull();
    expect(problem({ permissionOverride: "auto_edit" })).toBeNull();
    expect(problem({ skipPermissions: true })).toBeNull();
    expect(problem({ permissionOverride: "future" })).toContain("--permission-override");
    expect(problem({ skipPermissions: true, permissionOverride: "require_approvals" })).toContain("--skip-permissions");
  });

  it.each([1, 2])("repeats a pre-plan checking answer once and launches at most once (%i refusals)", async (checks) => {
    vi.useFakeTimers();
    try {
      const pending = run({ checks });
      await vi.runAllTimersAsync();
      const { report, calls } = await pending;
      expect(calls.slice(0, 2).map(({ body }) => body.prepareOnly)).toEqual([true, true]);
      expect(calls[0].body).toEqual(calls[1].body);
      if (checks === 1) {
        expect(report.error).toBeUndefined();
        expect(calls).toHaveLength(3);
        expect(calls[2].body).toMatchObject({ providerId: "codex", prepareOnly: false });
      } else {
        expect(calls).toHaveLength(2);
        expect(report.error.message).toContain("couldn't finish checking accounts");
      }
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not repeat a selection after a transport timeout during preparation", async () => {
    const requestBackend = vi.fn().mockRejectedValue(new BackendTransportError("backend_transport_timeout"));
    const { report } = await run({ options: { requestBackend } });
    expect(report.error).toBeDefined();
    expect(requestBackend).toHaveBeenCalledOnce();
    expect(requestBackend.mock.calls[0][1].body).toMatchObject({ providerId: "auto", prepareOnly: true });
  });

  it("does not offer a legacy fallback, send an account or retry an uncertain start", async () => {
    const old = await run({ capabilities: [start] });
    expect(old.report.error.code).toBe("agent_spawn_start_unsupported");
    expect(old.calls).toHaveLength(0);
    expect((await run({ options: { executionProfile: profile } })).calls).toHaveLength(0);
    const lost = await run({ lost: true });
    expect(lost.calls).toHaveLength(2);
    expect(lost.warn).not.toHaveBeenCalled();
  });

  it.each([
    plan => { plan.request.providerId = "auto"; },
    plan => { plan.request.permissionMode = "skip_permissions"; },
    plan => { plan.request.model = "other"; },
    plan => { plan.request.effort = "low"; },
    plan => { plan.request.executionProfile = { kind: "credential_reference", reference_id: "work" }; },
  ])("rejects a mismatched preview before applying it", async (change) => {
    const { report, calls } = await run({ change, options: { model: "requested", effort: "high" } });
    expect(report.error).toBeDefined();
    expect(calls).toHaveLength(1);
  });

  it("keeps a named model and effort and tolerates future reasons", async () => {
    const { report, calls } = await run({ notice: { reason: "new_reason" },
      options: { model: "requested", effort: "high" } });
    expect(report.error).toBeUndefined();
    expect(calls[1].body).toMatchObject({ model: "requested", effort: "high" });
    expect(validProviderNotice({ ...room, accountName: "unsafe\ntext" })).toBe(false);
    expect(RUN_HELP).toMatch(/--provider auto\s+Takes the service with the most usage left\./);
  });

  it("keeps only typed login reasons and the next known reset on a refusal", () => {
    const logins = [skipped, { providerId: "codex", executionProfile: profile,
      reason: "limit", limit: { window: "weekly", resetsAtMs: null } }];
    const details = { logins, nextRoomAtMs: 100000, other: "private" };
    const code = "agent_spawn_no_provider_room";
    expect(remoteRefusalDetails({}, { code, details }).logins).toBeUndefined();
    const result = remoteRefusalDetails({}, { code, details }, providerRefusal);
    expect(result).toMatchObject({ code, logins, nextRoomAtMs: 100000 });
    expect(result.other).toBeUndefined();
    expect(spawnFailureDetail({ remoteCode: code, ...result }).message).toContain("codex (work) — full");
    expect(remoteRefusalDetails({}, { code, details: { logins: [{ ...skipped, extra: true }] } }, providerRefusal).logins).toBeUndefined();
  });
});

it("reports an all-full reset only for a complete reading and never offers a missing registration", () => {
  const code = "agent_spawn_no_provider_room";
  const now = Date.now();
  const nextRoomAtMs = now + 3_600_000;
  const full = { providerId: "codex", executionProfile: profile,
    reason: "limit", limit: { window: "weekly", resetsAtMs: nextRoomAtMs } };
  const message = (other) => {
    const result = remoteRefusalDetails({}, { code, details: { logins: [full, other], nextRoomAtMs } }, providerRefusal);
    return spawnFailureDetail({ remoteCode: code, ...result }).message;
  };
  expect(message(full)).toContain("No account has room until");
  expect(message(skipped)).toContain("No account is known to have room");
  expect(message({ ...skipped, providerId: "antigravity", reason: "first_setup_open" }))
    .toContain("first setup isn't finished");
  expect(message({ ...skipped, reason: "not_installed",
    executionProfile: { kind: "credential_reference", reference_id: "old" } })).toContain("not installed");
  expect(message({ ...full, limit: { ...full.limit, resetsAtMs: now - 1 } })).not.toContain("No account has room until");
});

describe("Auto in the start queue", () => {
  const queue = "agent_spawn.queue.v1";
  const guard = "agent_spawn.queue.memory_guard.v1";
  const backend = (...capabilities) => ({ profile: {
    id: "server", transport: { kind: "ssh" }, expected: { capabilities },
  } });
  const options = {
    backend: backend(queue, guard, PROVIDER_CHOICE), providerId: "auto", startedByAgent: true,
    projectPath: "/repo", model: "named", effort: "high", interactionPreference: "native_cli",
    idempotencyKey: "run-wait", prompt: "Check fixtures", unattended: false,
  };
  const item = { position: 1, title: "Test", queueId: "queue-test", waitReason: {
    kind: "start_blocked", code: "agent_spawn_provider_checking",
  } };

  it.each([false, true])("defers the pick to the target, memory guard %s", async (memory) => {
    const requestBackend = vi.fn(async () => ({ result: { queued: true, item } }));
    const enqueue = memory ? enqueueAgentRunWhenMemoryShort : enqueueAgentRun;
    for (const permissionOverride of [undefined, "auto_edit"]) {
      requestBackend.mockClear();
      const result = await enqueue({ ...options, permissionOverride, requestBackend });
      expect(result.ok).toBe(true);
      expect(requestBackend).toHaveBeenCalledOnce();
      const [, request] = requestBackend.mock.calls[0];
      expect(request.operation).toBe("agent_spawn.queue.enqueue");
      expect(request.requiredCapabilities).toEqual([queue, PROVIDER_CHOICE, ...(memory ? [guard] : [])]);
      expect(request.body.onlyWhenMemoryShort).toBe(memory || undefined);
      expect(request.body.start).toMatchObject({
        providerId: "auto", place: { kind: "registered_path", path: "/repo" }, model: "named", effort: "high",
        permissionOverride: permissionOverride ?? "require_approvals", interactionPreference: "native_cli",
        idempotencyKey: "run-wait", note: "Check fixtures",
      });
      expect(request.body.start).not.toHaveProperty("executionProfile");
      expect(request.body.start).not.toHaveProperty("accountChoice");
    }
    expect(formatQueueWaitReason(item.waitReason)).toBe("waits while Dure checks accounts");
  });

  it("requires each target capability, respects --now and never reinterprets an account", async () => {
    const requestBackend = vi.fn();
    for (const target of [backend(queue, guard), backend(PROVIDER_CHOICE, guard)]) {
      const args = { ...options, requestBackend, backend: target };
      expect(await enqueueAgentRun(args)).toMatchObject({ ok: false, error: { code: "backend_capability_unsupported" } });
      expect(await enqueueAgentRunWhenMemoryShort(args)).toEqual({ queued: false });
    }
    for (const extra of [{ backend: backend(PROVIDER_CHOICE, queue) }, { executionProfile: profile }]) {
      expect(await enqueueAgentRunWhenMemoryShort({ ...options, ...extra, requestBackend })).toEqual({ queued: false });
    }
    expect(await maybeQueueAgentRun({ now: true }, { ...options, runParent: { startedByAgent: true } })).toBe(false);
    expect(requestBackend).not.toHaveBeenCalled();
  });

  it("ends the command on a lost or incomplete enqueue answer", async () => {
    for (const result of [undefined, {}, { queued: true }]) {
      const requestBackend = vi.fn(async () => {
        if (!result) throw new Error("Lost reply");
        return { result };
      });
      expect(await enqueueAgentRunWhenMemoryShort({ ...options, requestBackend })).toMatchObject({ ok: false });
      expect(requestBackend).toHaveBeenCalledOnce();
    }
    expect(await enqueueAgentRunWhenMemoryShort({
      ...options, requestBackend: async () => ({ result: { queued: false } }),
    })).toEqual({ queued: false });
  });
});

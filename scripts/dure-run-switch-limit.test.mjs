import { afterEach, expect, it, vi } from "vitest";
import { collectRunsCommand, formatRunsCommand, parseRunsOptions, runsCommandExitCode } from "../cli/lib/runs-command.mjs";
import { limitResetTime } from "../cli/lib/usage-pace.mjs";
import table from "../crates/dure-app/testdata/account-switch-limit.json";
import { refusal, runOf, runtimeOf, sendBackend } from "./fixtures/send-backend.mjs";

const now = 2_000_000_000_000;
const reset = now + 3_600_000;
const full = { usedPercent: 100, capturedAtMs: now, resetsAtMs: reset };
const opus = { ...full, model: "Opus" };
const target = { referenceId: "account-work", credentialGeneration: "generation-work" };
const code = "account_switch_limit_reached";
afterEach(() => vi.restoreAllMocks());

async function move({ usage, provider = "claude", model, current, name = "Work", flags = [], generation, replaced,
  stopped, busy, ownFolder, environment = {} }) {
  vi.spyOn(Date, "now").mockReturnValue(now);
  const agentId = "agent-chat";
  const runtime = runtimeOf(agentId, { interactionProfile: "structured_protocol" });
  Object.assign(runtime.receipt, { providerId: provider, model, providerConversationRef: "conversation" });
  runtime.projectionContext.agent.providerId = provider;
  if (current) runtime.receipt.executionProfile = { kind: "credential_reference",
    reference_id: target.referenceId, credential_generation: target.credentialGeneration };
  const f = sendBackend({
    capabilities: ["account_recovery.login_observation.v1", "agent_runtime.transition.at_rest.v1"],
    runs: [runOf({ agentId, name: "worker", providerId: provider })],
    answers: {
      "agent_runtime.projection.inspect": () => stopped ? { schemaVersion: 1, agentId, state: "closed", stage: "stopped",
        operationId: "close-operation", projectionContext: runtime.projectionContext,
        source: { selectionRevision: 1, interactionProfile: "structured_protocol",
          launchSelection: { model, effort: null, permissionMode: "default" } } } : runtime,
      "provider_recovery.get": ({ body }) => ({ schemaVersion: 1, selectedAccounts: [],
        ownConversations: ownFolder ? [{ ...target, providerId: provider, keptFolder: "old-work" }] : [],
        profiles: replaced && body.observeLogin ? [] : [{ schemaVersion: 1, providerId: provider, ...target }],
        names: [{ ...target, name }],
        logins: body.observeLogin === target.referenceId ? [{ credentialGeneration: generation ?? target.credentialGeneration,
          usage, email: "private@example.invalid" }] : undefined }),
      "agent_runtime.transition": ({ body }) => {
        if (busy) throw refusal("agent_runtime_source_busy");
        return { schemaVersion: 1, receipt: {
          ...runtime.receipt, selectionRevision: 2, executionProfile: body.targetExecutionProfile } };
      },
    },
  });
  const opts = parseRunsOptions(["switch-account", "worker", "--account", target.referenceId, ...flags]);
  const report = await collectRunsCommand({ ...f, opts, resolveBackend: async () => f.backend, environment });
  return { report, text: formatRunsCommand(report), operations: f.operations(), requests: f.requests };
}

it.each(table)("checks the target before a switch: $name", async (row) => {
  const capturedAtMs = now - (row.ageSeconds ?? 0) * 1000;
  const weeklyReset = reset + (row.weeklyDelaySeconds ?? 0) * 1000;
  const usage = { capturedAtMs, weekly: { capturedAtMs, usedPercent: row.weekly, resetsAtMs: weeklyReset },
    fiveHour: { capturedAtMs, usedPercent: row.fiveHour, resetsAtMs: reset - 1000 },
    modelWeekly: [{ ...opus, capturedAtMs, usedPercent: row.opus }], credits: { balance: row.balance } };
  const { report, text, requests, operations } = await move({ usage, provider: row.provider, model: row.model,
    flags: ["--confirm-restart", "--json"] });
  expect(requests.some(({ body }) => body.observeLogin === target.referenceId)).toBe(true);
  if (!row.window) {
    expect(report.accountSwitch.state).toBe("completed");
    return;
  }
  const until = limitResetTime(row.window === "5h" ? reset - 1000 : row.scope ? reset : weeklyReset);
  const message = `Work has used up its ${row.window} limit${row.scope ? " for " + row.scope : ""} until ${until}. ` +
    "To move the agent there all the same, add --anyway.";
  expect(text).toBe(message);
  expect(runsCommandExitCode(report)).not.toBe(0);
  expect(report).toMatchObject({ ok: false, error: { code, message },
    accountSwitch: { ok: false, execution: "not_requested", error: { code, message } } });
  expect(JSON.stringify(report)).not.toContain("private@");
  expect(operations.filter((op) => !["agent_spawn.list", "agent_runtime.projection.inspect", "provider_recovery.get"].includes(op)))
    .toEqual([]);
});

it.each([
  ["missing", null], ["no capture", { weekly: { ...full, capturedAtMs: null } }, "codex"],
  ["future model reading", { capturedAtMs: now, modelWeekly: [{ ...opus, capturedAtMs: now + 1 }] }],
  ["reset", { modelWeekly: [{ ...opus, resetsAtMs: now }] }],
  ["unknown reset", { modelWeekly: [{ ...opus, resetsAtMs: null }] }],
  ["unlimited", { weekly: full, credits: { unlimited: true } }, "codex"],
  ["unknown Claude extra usage", { weekly: full }],
  ["a full Claude five hours alone", { fiveHour: full }],
  ["a full Claude week and another model's limit", { weekly: full, modelWeekly: [{ ...opus, model: "Sonnet" }] }],
  ["another login", { modelWeekly: [opus] }, "claude", "another"],
])("allows a switch with %s", async (_, usage, provider, generation) => {
  const { report, requests } = await move({ usage, model: "opus", provider, generation, flags: ["--confirm-restart"] });
  expect(requests.some(({ body }) => body.observeLogin === target.referenceId)).toBe(true);
  expect(report.accountSwitch.state).toBe("completed");
});

it("refuses the preview without exposing the login name if it is an address", async () => {
  const { text, report } = await move({ name: "private@example.invalid", model: "opus",
    usage: { modelWeekly: [{ ...opus, capturedAtMs: now - 1_800_000 }] } });
  expect(report.error?.code).toBe(code);
  expect(text).toContain(target.referenceId);
  expect(JSON.stringify(report)).not.toContain("private@");
});

it("keeps a full model window after a newer general reading", async () => {
  const usage = { capturedAtMs: now, modelWeekly: [{ ...opus, capturedAtMs: now - 1_800_001 }] };
  const { report } = await move({ model: "opus", usage, flags: ["--confirm-restart"] });
  expect(report.error?.code).toBe(code);
});

it("checks a stopped agent immediately even with --when-idle", async () => {
  const { report, operations } = await move({ stopped: true, model: "opus", usage: { modelWeekly: [opus] },
    flags: ["--confirm-restart", "--when-idle"] });
  expect(report.error?.code).toBe(code);
  expect(operations).not.toContain("agent_runtime.transition");
});

it("refuses a self-scheduled --when-idle switch to an account at its limit without --anyway", async () => {
  const { report, operations } = await move({ model: "opus", usage: { modelWeekly: [opus] },
    environment: { DURE_AGENT_ID: "agent-chat" },
    flags: ["--confirm-restart", "--when-idle"] });
  expect(report.error?.code).toBe(code);
  expect(operations).not.toContain("agent_runtime.transition");
  // With --anyway, it proceeds.
  const forced = await move({ model: "opus", usage: { modelWeekly: [opus] },
    environment: { DURE_AGENT_ID: "agent-chat" },
    flags: ["--confirm-restart", "--when-idle", "--anyway"] });
  expect(forced.report.ok).toBe(true);
});

it.each(["preview", "completed"])("keeps the registered label in the %s", async (state) => {
  const name = "Research @ West";
  const { report, text } = await move({ name, flags: state === "preview" ? [] : ["--confirm-restart"] });
  expect(report.accountSwitch).toMatchObject({ state, accountLabel: name });
  expect(text).toContain(`account ${name} (${state})`);
  if (state === "preview") expect(text).toContain(`--account '${name}'`);
});

it("keeps --anyway in both retries after a busy refusal", async () => {
  const { report, text } = await move({ busy: true, flags: ["--confirm-restart", "--anyway"] });
  expect(report.accountSwitch.state).toBe("refused");
  expect(text).toMatch(/Retry once the session is idle: dure runs switch-account .* --anyway/);
  expect(text).toMatch(/Or wait and switch as soon as it is idle: dure runs switch-account .* --anyway --when-idle/);
  expect(report.accountSwitch.continuation.retry).not.toContain("--anyway");
});

it("keeps --anyway alongside the separate agreement in not_agreed", async () => {
  const { report, text, operations } = await move({ provider: "antigravity", ownFolder: true,
    flags: ["--anyway", "--confirm-restart"] });
  expect(report.accountSwitch.state).toBe("not_agreed");
  expect(operations).not.toContain("agent_runtime.transition");
  expect(text).toMatch(/Apply and agree: dure runs switch-account .* --share-conversations --anyway/);
});

it("keeps --anyway on the exact scheduled retry", async () => {
  const { report } = await move({ flags: ["--confirm-restart", "--anyway", "--when-idle"] });
  const { start, retry } = report.accountSwitch.continuation;
  expect(retry).toEqual(start);
  expect(retry.filter((arg) => arg === "--anyway")).toHaveLength(1);
});

it.each(["--anyway", "--when-idle", "current"])("leaves %s alone", async (option) => {
  const current = option === "current";
  const { text, requests, report } = await move({ model: "opus", usage: { modelWeekly: [opus] },
    current, flags: current ? [] : ["--confirm-restart", option] });
  expect(report.accountSwitch.state).toBe(current ? "unchanged" : "completed");
  expect(text).not.toContain("used up");
  expect(requests.some(({ body }) => body.observeLogin)).toBe(false);
});

it("keeps --anyway in the preview's Apply command", async () => {
  expect((await move({ flags: ["--anyway"] })).text).toMatch(/Apply: dure runs switch-account .*--anyway/);
});

it("does not blame a login whose registration changed while it was being observed", async () => {
  const { report } = await move({ replaced: true, model: "opus", usage: { modelWeekly: [opus] } });
  expect(report.accountSwitch.state).toBe("preview");
});

it("does not match an unreadable model to a model window or group", async () => {
  const { report } = await move({ model: {}, usage: { modelWeekly: [opus] } });
  expect(report.accountSwitch.state).toBe("preview");
});

it("names the selected model's quota group", async () => {
  const usage = { groupWindows: [{ ...full, group: "Gemini Models", window: "5h" }] };
  const { report, text } = await move({ provider: "antigravity", model: "gemini-4-neon", usage });
  expect(report.error?.code).toBe(code);
  expect(text).toContain("5h limit for Gemini Models");
});

it("ignores a future reading before choosing the last full group window", async () => {
  const group = "Gemini Models";
  const usage = { groupWindows: [
    { ...full, group, window: "5h" },
    { ...full, group, window: "weekly", capturedAtMs: now + 1, resetsAtMs: reset + 86_400_000 },
  ] };
  const { text } = await move({ provider: "antigravity", model: "gemini-4-neon", usage });
  expect(text).toContain(`5h limit for Gemini Models until ${limitResetTime(reset)}`);
});

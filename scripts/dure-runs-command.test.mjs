import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";
import { defaultAgentRunName } from "../cli/lib/agent-run.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { remoteRefusalDetails } from "../cli/lib/backend-transport-error.mjs";
import { LocalBackendError } from "../cli/lib/local-backend-error.mjs";
import { agentRuntimeChangeOutcome, agentRuntimeRestartChange, sameAgentExecutionProfile,
} from "../cli/lib/contracts/agent-runtime.mjs";
import { MANAGED_REHOST_RUNNING_EXIT_CODE, formatManagedRehostNamed } from "../cli/lib/managed-rehost-named.mjs";
import { CONVERSATION_RESOLVE_CAPABILITY } from "../cli/lib/conversation-holders.mjs";
import { cloudResumeRefusal } from "../cli/lib/run-launch.mjs";
import { RUNS_HELP, collectRunsCommand, formatRunsCommand, parseRunsOptions, runsCommandExitCode } from "../cli/lib/runs-command.mjs";
import { collectRunAccountSwitch, formatRunAccountSwitch } from "../cli/lib/run-account-switch.mjs";
import { formatConversationAgentResume } from "../cli/lib/conversation-agent-resume.mjs";
import { AGENT_RUNTIME_PRESENTATION_CAPABILITY, agentRuntimePresentationRequest, APP_HOST_TARGET_FEATURE,
  currentRunPresentationPlan, presentAgentRuntime, registerAgentRunInBackground, RUN_BACKGROUND_CAPABILITY,
  runPresentationRequest } from "../cli/lib/run-presentation.mjs";
import { canonicalNativeReceipt, request as spawnRequest, succeededNativeReceipt, succeededStructuredReceipt } from "./fixtures/agent-spawn-receipts.mjs";
import { runOf, sendBackend, sessionRow, SHOW } from "./fixtures/send-backend.mjs";
import { NATIVE_SESSION_RESOLVE_CAPABILITY, runtimeStateLabel } from "../cli/lib/run-agent-selection.mjs";
import { lookUntilIdle, withSourceBusyGuidance } from "../cli/lib/runtime-source-busy.mjs";
import { hmuxSession } from "./lib/dure-session-test-fixture.mjs";
import { AGENT_MANAGER_CAPABILITY, AGENT_MANAGER_SERVERS_CAPABILITY } from "../cli/lib/agent-manager-choice.mjs";

function fixture() {
  const receipt = succeededNativeReceipt();
  const plan = receipt.plan;
  const session = receipt.completed.find((s) => s.stage === "runtime_launch").evidence.session;
  const entry = { operationId: receipt.operationId, agentId: plan.agentId, name: plan.request.agentName,
    providerId: plan.request.providerId, workspaceId: plan.workspaceId, projectId: plan.authority.projectId,
    launchState: receipt.state, createdAtMs: receipt.createdAtMs, updatedAtMs: receipt.updatedAtMs };
  const runtime = { schemaVersion: 1, state: "stable", receipt: { schemaVersion: 1,
    agentId: plan.agentId, selectionRevision: 1, providerId: entry.providerId,
    executionProfile: plan.request.executionProfile, permissionMode: plan.request.permissionMode,
    authority: { interactionProfile: "native_cli", authority: {
      ...session, runtimeWorkspaceId: plan.workspaceId,
      binding: { agentId: plan.agentId, sessionId: session.sessionId, runtimeKindId: "runtime.hmux" },
    } } }, projectionContext: { schemaVersion: 1, identity: { kind: "registered" },
      agent: { agentId: plan.agentId, providerId: entry.providerId, workspaceId: plan.workspaceId },
      workspace: { workspaceId: plan.workspaceId, projectId: entry.projectId, rootPath: "/repo" },
      project: { projectId: entry.projectId, rootPath: "/repo" } } };
  const page = { schemaVersion: 1, runs: [entry], nextCursor: null };
  const requestBackend = vi.fn(async (_profile, request) => ({ result:
    request.operation === "agent_spawn.list" ? page :
    request.operation === "agent_spawn.status" ? { schemaVersion: 1, receipt } : runtime }));
  const backend = { profile: { id: "local", transport: { kind: "local" } } };
  // A start is watched only where a test says what the watch sees.
  return { receipt, entry, runtime, page, requestBackend, backend, watch: async () => null,
    resolveBackend: async () => backend, opts: { rest: ["show", entry.name] } };
}

/** What a command asked its backend, in order. */
const operations = (f) => f.requestBackend.mock.calls.map((call) => call[1].operation);

/** What an account switch asks its backend before its Apply. The last read
 * says whether the last turn failed. */
/** Whether another Agent goes by a word that named one in the app's list (#1978). */
const NAME_CHECK = ["agent_spawn.list"];

const switchReads = (mode = "native_cli") => ["agent_spawn.list", "agent_runtime.projection.inspect", "provider_recovery.get",
  mode === "native_cli" ? "sessions.show" : "agent_conversation.inspect"];

/** What a backend lists when it keeps a change for its Agent's rest (#3902). */
const AT_REST = "agent_runtime.transition.at_rest.v1";

/** A virtual clock: waiting advances time instead of blocking the test. */
function fakeClock() {
  let time = 0;
  return { now: () => time, sleep: async (ms) => { time += Math.max(1, ms); } };
}

/** Read-only native lookups: the recovery journal and the source session's Host. */
const readOnlyNative = (argv) => argv[1] === "managed-rehost-resolve" || (argv[2] === "session" && argv[3] === "show");

/**
 * A native broker over one in-memory recovery journal, keyed by source. Like
 * Hmux it refuses a second operation for a source that already holds one, and
 * an operation another executor is applying stays pending (`applying`) until
 * the test completes it.
 */
function fakeHmuxJournal() {
  const journal = new Map();
  const calls = [];
  const resolution = (fields) => ({ kind: "success", stdout: JSON.stringify({
    schema: "hmux-managed-rehost-resolution-v1", schemaVersion: 1, ...fields }) });
  const refused = (code) => ({ kind: "nonzero", stdout: JSON.stringify({ schema: "hmux-managed-rehost-v1",
    schemaVersion: 1, state: "refused", error: { code, message: `${code}: refused` } }) });
  const run = vi.fn(async (argv) => {
    calls.push(argv.slice(1));
    const value = (flag) => argv.includes(flag) ? argv[argv.indexOf(flag) + 1] : undefined;
    const source = { sessionId: value("--session"), workspaceId: value("--workspace") };
    const key = `${source.workspaceId}\0${source.sessionId}`;
    const operationId = value("--operation-id");
    const entry = journal.get(key);
    const successor = { sessionId: `successor-of-${source.sessionId}`, workspaceId: source.workspaceId };
    const receipt = (replayed) => ({ kind: "success", stdout: JSON.stringify({ schema: "hmux-managed-rehost-v1",
      schemaVersion: 1, operationId, replayed, sourceStopReceipt: source, replacementReceipt: successor }) });
    // The source's Host still answers, so a restart asks it for its own conversation.
    if (argv[2] === "session" && argv[3] === "show") return { kind: "success", stdout: JSON.stringify({ health: "healthy" }) };
    switch (argv[1]) {
      case "managed-rehost-resolve":
        if (!entry || (operationId && entry.operationId !== operationId)) return resolution({ state: "not_found", source });
        return entry.state === "completed"
          ? resolution({ state: "resolved", operationIds: [entry.operationId], sourceGeneration: source,
            currentGeneration: successor })
          : resolution({ state: "retry_required", code: "hmux_managed_rehost_retry_required",
            operationId: entry.operationId, source });
      case "managed-rehost-start":
        if (entry && entry.operationId !== operationId) return refused("hmux_managed_rehost_source_changed");
        if (!entry) {
          journal.set(key, { operationId, state: "applying" });
          return { kind: "timeout" };
        }
      // A replayed start of the same operation behaves like reconcile.
      // falls through
      case "managed-rehost-reconcile":
        if (!entry || entry.operationId !== operationId) return refused("hmux_managed_rehost_retry_required");
        return entry.state === "completed" ? receipt(true) : refused("hmux_recovery_busy");
      default:
        throw new Error(`Unexpected native command: ${argv[1]}`);
    }
  });
  return { run, calls, journal,
    complete: () => { for (const entry of journal.values()) entry.state = "completed"; } };
}

function dormantFixture() {
  const f = fixture();
  const asleep = { schemaVersion: 1, state: "transitioning", agentId: f.entry.agentId,
    projectionContext: f.runtime.projectionContext, operationId: "sleep-operation",
    stage: "source_stopped", journalRevision: 3, targetInteractionProfile: "native_cli",
    targetExecutionProfile: { kind: "provider_default" }, deferredTarget: { state: "waiting" } };
  f.requestBackend.mockImplementation(async (_profile, request) => {
    if (request.operation === "agent_spawn.list") return { result: f.page };
    if (request.operation === "agent_runtime.projection.inspect") return { result: asleep };
    if (request.operation === "agent_runtime.wake") return { result: f.runtime };
    throw new Error(`Unexpected operation: ${request.operation}`);
  });
  return { ...f, asleep, opts: { rest: ["resume", f.entry.name] }, run: vi.fn() };
}

describe("durable Run commands", () => {
  it.each(["resume", "show", "switch-account"])("names the Agent blocking a requested Chat wake in runs %s", async (action) => {
    const f = dormantFixture();
    Object.assign(f.asleep, { targetInteractionProfile: "structured_protocol",
      deferredTarget: { state: "requested" }, conversationHolderSessionId: "session-held",
      conversationHolder: { agentId: "agent-2", name: "Reviewer" } });
    const loadRegistry = () => ({ state: "available", agents: [{ id: "agent-2", name: "Reviewer" }] });
    const args = [action, f.entry.name, ...(action === "switch-account" ? ["--account", "work"] : [])];
    const report = await collectRunsCommand({ ...f, loadRegistry, opts: parseRunsOptions(args) });
    const conflict = { code: "hmux_managed_conversation_writer_conflict" };
    expect(report).toMatchObject(action === "show" ? { ok: true, resumeRefusal: conflict } : { ok: false, error: conflict });
    expect(formatRunsCommand(report)).toContain("Reviewer is using this conversation. This agent continues once Reviewer stops.");
    expect(formatRunsCommand(report)).toContain("dure stop Reviewer --backend local");
    expect(formatRunsCommand(report)).not.toMatch(/session-held|goes on by itself|Recover:|Switch account:/);
    expect(operations(f)).toEqual(["agent_spawn.list", "agent_runtime.projection.inspect"]);
    expect(f.run).not.toHaveBeenCalled();
  });

  it.each(["source ID", "duplicate name", "missing registry"])("uses the exact holder ID for a %s in a requested Chat wake", async (cause) => {
    const f = dormantFixture();
    const name = cause === "source ID" ? f.entry.agentId : "Reviewer";
    const holder = { agentId: "agent-2", name };
    const agents = [{ id: f.entry.agentId, name: f.entry.name }, { id: holder.agentId, name }];
    if (cause === "duplicate name") agents.push({ id: "agent-3", name });
    Object.assign(f.asleep, { targetInteractionProfile: "structured_protocol", deferredTarget: { state: "requested" },
      conversationHolderSessionId: "session-held", conversationHolder: holder });
    const loadRegistry = cause === "missing registry" ? undefined : () => ({ state: "available", agents });
    const report = await collectRunsCommand({ ...f, loadRegistry });
    const text = formatRunsCommand(report);
    expect(text).toContain(`${name} is using this conversation.`);
    expect(text).toContain("dure stop agent-2 --backend local");
    expect(text).not.toContain(`dure stop ${f.entry.name}`);
  });

  it("previews a stopped deferred source using the existing wake fence without mutation", async () => {
    const f = dormantFixture();
    const report = await collectRunsCommand(f);
    expect(report.ok).toBe(true);
    const c = report.recovery.continuation;
    expect(c).toMatchObject({ kind: "runtime_wake", operationId: "sleep-operation", expectedJournalRevision: 3 });
    expect(c.start).toEqual(["runtime", "wake", f.entry.agentId, "--operation-id", "sleep-operation",
      "--expected-revision", "3", "--idempotency-key", c.requestId, "--backend", "local", "--json"]);
    expect(c.retry).toEqual(c.start);
    expect(c.status).toEqual(["runtime", "get", f.entry.agentId, "--backend", "local", "--json"]);
    expect(c.publish).toBeUndefined();
    expect(f.requestBackend.mock.calls.map((c) => c[1].operation)).toEqual(["agent_spawn.list", "agent_runtime.projection.inspect"]);
    expect(f.run).not.toHaveBeenCalled();
    expect(formatRunsCommand(report)).toContain("Wake:");
  });

  it("confirmed resume wakes and publishes through the backend once, without native rehost", async () => {
    const f = dormantFixture();
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: true, recovery: { state: "completed", backendExecution: "completed", publication: "published", result: f.runtime } });
    const c = report.recovery.continuation;
    expect(f.requestBackend.mock.calls.map((c) => c[1].operation)).toEqual(["agent_spawn.list", "agent_runtime.projection.inspect", "agent_runtime.wake"]);
    expect(f.requestBackend.mock.calls[2][1]).toMatchObject({ requestId: c.requestId,
      requiredCapabilities: ["agent_runtime.wake"], body: { schemaVersion: 1,
        agentId: f.entry.agentId, operationId: "sleep-operation", expectedJournalRevision: 3 } });
    expect(f.run).not.toHaveBeenCalled();
    expect(formatRunsCommand(report)).toContain("backend completed");
  });

  it("says what a start it made waits on, and watches none it did not make (#4102)", async () => {
    const f = dormantFixture();
    const watch = vi.fn(async () => ({ on: "login", agentId: f.entry.agentId, sessionId: "session-2", workspaceId: "workspace-1" }));
    const preview = await collectRunsCommand({ ...f, watch });
    expect(preview).not.toHaveProperty("startWait");
    expect(watch).not.toHaveBeenCalled();
    const report = await collectRunsCommand({ ...f, watch, opts: { ...f.opts, confirmRestart: true } });
    expect(watch).toHaveBeenCalledWith(expect.objectContaining({ agentId: f.entry.agentId, providerId: f.entry.providerId }));
    expect(report).toMatchObject({ ok: true, recovery: { state: "completed" }, startWait: { on: "login" } });
    expect(runsCommandExitCode(report)).toBe(0);
    expect(formatRunsCommand(report)).toContain("It runs, but it is not working yet. The agent's account is not signed in");
  });

  it.each(["lost_response", "pending", "closed"])("retains exact wake commands after %s without replay or success", async (outcome) => {
    const f = dormantFixture();
    f.requestBackend.mockImplementation(async (_profile, request) => {
      if (request.operation === "agent_spawn.list") return { result: f.page };
      if (request.operation === "agent_runtime.projection.inspect") return { result: f.asleep };
      if (outcome === "lost_response") throw new Error("response lost");
      return { result: outcome === "pending" ? { ...f.asleep, stage: "target_started" } :
        { schemaVersion: 1, state: "closed", agentId: f.entry.agentId, operationId: "sleep-operation", stage: "closed" } };
    });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report.ok).toBe(false);
    expect(report.recovery.publication).not.toBe("published");
    expect(report.recovery.continuation.retry).toEqual(report.recovery.continuation.start);
    expect(formatRunsCommand(report)).toContain("Status:");
    expect(f.requestBackend).toHaveBeenCalledTimes(3);
    expect(f.run).not.toHaveBeenCalled();
  });

  it("confirmed resume wakes a hibernated Chat agent the same way (#2071)", async () => {
    const f = dormantFixture();
    f.asleep.targetInteractionProfile = "structured_protocol";
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: true, recovery: { state: "completed", backendExecution: "completed",
      continuation: { kind: "runtime_wake", operationId: "sleep-operation", expectedJournalRevision: 3 } } });
    expect(f.requestBackend.mock.calls.map((c) => c[1].operation)).toEqual(["agent_spawn.list", "agent_runtime.projection.inspect", "agent_runtime.wake"]);
    expect(f.run).not.toHaveBeenCalled();
  });

  it.each([
    { deferredTarget: undefined }, { deferredTarget: { state: "future" } },
    { journalRevision: 0 }, { operationId: "" },
  ])("refuses an incomplete or different stopped boundary: %j", async (change) => {
    const f = dormantFixture();
    Object.assign(f.asleep, change);
    expect((await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } })).ok).toBe(false);
    expect(f.requestBackend).toHaveBeenCalledTimes(2);
    expect(f.run).not.toHaveBeenCalled();
  });
  it("lists retained launches without consulting a client or treating success as live", async () => {
    const f = fixture();
    const report = await collectRunsCommand({ ...f, opts: { rest: ["list"] } });
    expect(report).toMatchObject({ ok: true, runs: [f.entry], nextCursor: null });
    expect(operations(f)).toEqual(["agent_spawn.list", "sessions.list", "agent_runtime.projection.inspect"]);
    expect(report.runs[0]).toMatchObject({ recovery: "unknown", liveness: "unknown" });
    expect(formatRunsCommand(report)).toContain("not liveness");
  });
  it.each([
    [false, undefined, "healthy", "alive", "on"],
    [true, "pinned", "exited", "exited", "off"],
    [false, "unlisted", "exited", "exited", "off"],
    [false, undefined, "exited", "exited", "on"],
  ])("lists recovery and current liveness in JSON and text (%s/%s/%s)", async (pinned, kept, health, live, recovery) => {
    const f = fixture();
    f.backend.profile.expected = { capabilities: ["account_recovery.boundary.v1"] };
    const authority = f.runtime.receipt.authority.authority;
    // The original launch session can be different after an account switch.
    f.entry.sessionId = "old-launch-session";
    const row = hmuxSession(1, { session_id: authority.binding.sessionId, workspace_id: authority.runtimeWorkspaceId,
      runner_principal: authority.runnerPrincipal, runner_instance: authority.runnerInstance,
      channel_epoch: authority.channelEpoch, host_instance_id: authority.hostInstanceId, terminal_epoch: authority.terminalEpoch,
      health, ...(health === "exited" ? { lifecycle: "exited", effectiveLifecycle: "exited", manifestLifecycle: "exited" } : {}) });
    f.requestBackend.mockImplementation(async (_profile, request) => ({ result:
      request.operation === "agent_spawn.list" ? f.page :
      request.operation === "sessions.list" ? { schemaVersion: 1, complete: true, sessions: [row] } :
      request.operation === "agent_recovery.pin.get" ? { schemaVersion: 1, agentId: f.entry.agentId, pinned,
        pinnedAtMs: pinned ? 100 : null, ...(kept ? { kept } : {}) } : f.runtime }));
    const report = await collectRunsCommand({ ...f, opts: { rest: ["list"] } });
    expect(report.runs[0]).toMatchObject({ recovery, liveness: live });
    expect(formatRunsCommand(report)).toContain(`${f.entry.name}\t${f.entry.providerId}\t${recovery}\t${live}\t`);
    expect(operations(f).every((operation) => ["agent_spawn.list", "sessions.list", "agent_recovery.pin.get",
      "agent_runtime.projection.inspect"].includes(operation))).toBe(true);
  });
  it.each(["alive", "exited", "unknown"])("reads Chat liveness as %s without waking it", async (live) => {
    const f = fixture();
    const receipt = succeededStructuredReceipt();
    const binding = receipt.completed.find((step) => step.stage === "structured_launch").evidence.binding;
    f.runtime.receipt.authority = { interactionProfile: "structured_protocol", binding };
    const chatRuntime = { agentId: binding.agentId, interactionSessionId: binding.interactionSessionId,
      timelineEpoch: binding.timelineEpoch, lifecycle: "running", activity: "waiting", attention: "none",
      turnCompletedSequence: "1", executionProfile: binding.executionProfile };
    const rows = [{ item: { itemId: "exit", body: { type: "lifecycle", state: "session_exited", detail: null } } }];
    if (live === "unknown") rows.push({ item: { itemId: "ready", body: { type: "lifecycle", state: "session_ready" } } });
    f.requestBackend.mockImplementation(async (_profile, request) => ({ result:
      request.operation === "agent_spawn.list" ? f.page :
      request.operation === "sessions.list" ? { schemaVersion: 1, complete: true,
        sessions: live === "alive" ? [hmuxSession(1, { chatRuntime })] : [] } :
      request.operation === "agent_conversation.read" ? { read: { type: "page", page: { binding, rows } } } : f.runtime }));
    const report = await collectRunsCommand({ ...f, opts: { rest: ["list"] } });
    expect(report.runs[0].liveness).toBe(live);
    expect(formatRunsCommand(report)).toContain(`\tunknown\t${live}\t`);
    expect(operations(f)).not.toContain("agent_runtime.wake");
  });
  it.each([
    ["as resting where its backend says since when", { restingSinceMs: 1_000_000 }, "resting", "resting 2d 3h"],
    // Such as a Chat that ended at its limit, or any on an older backend.
    ["as exited where its backend does not say that it rests", {}, "exited", "exited"],
  ])("lists a Run whose agent waits to be woken %s, without waking it", async (_, since, liveness, cell) => {
    const f = dormantFixture();
    Object.assign(f.asleep, since);
    const report = await collectRunsCommand({ ...f, opts: { rest: ["list"] } });
    expect(report.runs[0]).toMatchObject({ liveness, ...since });
    expect(Object.hasOwn(report.runs[0], "restingSinceMs")).toBe(Object.hasOwn(since, "restingSinceMs"));
    expect(formatRunsCommand(report, 1_000_000 + 51 * 3_600_000)).toContain(`\tunknown\t${cell}\t`);
    expect(operations(f)).not.toContain("agent_runtime.wake");
  });
  it("keeps a Run visible with unknown facts when observation fails", async () => {
    const f = fixture();
    f.backend.profile.expected = { capabilities: ["account_recovery.boundary.v1"] };
    f.requestBackend.mockImplementation(async (_profile, request) => {
      if (request.operation === "agent_spawn.list") return { result: f.page };
      throw new Error("backend unavailable");
    });
    const report = await collectRunsCommand({ ...f, opts: { rest: ["list"] } });
    expect(report).toMatchObject({ ok: true, runs: [{ recovery: "unknown", liveness: "unknown" }] });
    expect(formatRunsCommand(report)).toContain("\tunknown\tunknown\t");
  });
  it.each(["claim", "run", undefined])("shows pull requests with source %s and keeps the backend JSON", async (source) => {
    const f = fixture();
    const pr = { number: 7, url: "https://github.com/example/app/pull/7", state: "opened", openedAtMs: 1000,
      ...(source && { source }) };
    f.entry.pullRequests = [pr];
    const list = await collectRunsCommand({ ...f, opts: parseRunsOptions(["list", "--json"]) });
    const show = await collectRunsCommand({ ...f, opts: parseRunsOptions(["show", f.entry.name, "--json"]) });
    expect(formatRunsCommand(list, 3_601_000)).toContain("\t#7 opened");
    expect(formatRunsCommand(show, 3_601_000)).toContain(`Pull request #7: opened 1h ago (${pr.url})`);
    expect(JSON.parse(JSON.stringify(list)).runs[0].pullRequests).toEqual([pr]);
    expect(JSON.parse(JSON.stringify(show)).run.pullRequests).toEqual([pr]);
    expect(RUNS_HELP).toContain("pullRequests[].source");
    expect(RUNS_HELP).toContain("one the agent claimed");
    expect(formatRunsCommand(show, 3_601_000).includes("claimed branch")).toBe(source === "claim");
  });
  it("lists each Run's observed pull request and the repositories it cannot observe", async () => {
    const f = fixture();
    const now = Date.UTC(2026, 11, 6, 12);
    f.page.runs[0] = { ...f.entry, pullRequests: [
      { number: 9, url: "https://github.com/example/app/pull/9", openedAtMs: now - 9 * 3_600_000 },
      { number: 12, url: "https://github.com/example/app/pull/12", openedAtMs: now - 5 * 3_600_000,
        mergedAtMs: now - 2 * 3_600_000 },
    ] };
    f.page.pullRequestObservation = [
      { repository: "/work/app/.git", reason: "not_authenticated", sinceMs: now - 600_000, retryAtMs: now + 60_000 },
      { repository: "/work/big/.git", reason: "rate_limited", sinceMs: now, retryAtMs: now + 900_000 },
    ];
    const report = await collectRunsCommand({ ...f, opts: { rest: ["list"] } });
    expect(formatRunsCommand(report, now).split("\n")).toEqual([
      "NAME\tPROVIDER\tRECOVERY\tLIVE\tLAUNCH STATE (not liveness)\tPULL REQUEST",
      `${f.entry.name}\t${f.entry.providerId}\tunknown\tunknown\t${f.entry.launchState}\t#12 merged +1`,
      "Pull requests in /work/app are not observed: the GitHub CLI is not signed in on the backend's host; run gh auth login there (since 10m ago).",
      "Pull requests in /work/big are not observed: the GitHub API rate limit is spent until it resets (since just now).",
    ]);
    const shown = await collectRunsCommand({ ...f, opts: { rest: ["show", f.entry.name] } });
    const lines = formatRunsCommand(shown, now).split("\n");
    expect(lines).toContain("Pull request #9: opened 9h ago (https://github.com/example/app/pull/9)");
    expect(lines).toContain("Pull request #12: merged 2h ago, opened 5h ago (https://github.com/example/app/pull/12)");
  });
  it.each([
    ["closed", 2, 3, "closed 2h ago, reopened 3h ago"],
    ["reopened", 3, 2, "reopened 2h ago, closed 3h ago"],
  ])("shows a %s pull request and preserves the host times in --json", async (state, closed, reopened, times) => {
    const f = fixture();
    const now = Date.UTC(2026, 11, 6, 12);
    const pr = { number: 12, url: "https://github.com/example/app/pull/12", state,
      openedAtMs: now - 5 * 3_600_000, closedAtMs: now - closed * 3_600_000, reopenedAtMs: now - reopened * 3_600_000 };
    f.page.runs[0] = { ...f.entry, pullRequests: [pr] };
    const list = await collectRunsCommand({ ...f, opts: parseRunsOptions(["list", "--json"]) });
    const show = await collectRunsCommand({ ...f, opts: parseRunsOptions(["show", f.entry.name, "--json"]) });
    expect(JSON.parse(JSON.stringify(list)).runs[0].pullRequests).toEqual([pr]);
    expect(JSON.parse(JSON.stringify(show)).run.pullRequests).toEqual([pr]);
    expect.soft(formatRunsCommand(list, now)).toContain(`\t#12 ${state}`);
    expect(formatRunsCommand(show, now)).toContain(`Pull request #12: ${times}, opened 5h ago (${pr.url})`);
  });
  it.each([
    ["opened", "failed"], ["opened", "passed"], ["reopened", "running"],
    ["merged", "running"], ["closed", "failed"], ["opened", undefined],
  ])("shows %s with %s checks only while open and keeps them in JSON", async (state, result) => {
    const f = fixture();
    const now = Date.UTC(2026, 11, 6, 12);
    const checks = { state: result, headCommit: "abcdef12".repeat(5), atMs: now - 600_000 };
    const pr = { number: 12, url: "https://github.com/example/app/pull/12", state,
      openedAtMs: now - 3_600_000, ...(result ? { checks } : {}) };
    f.page.runs[0] = { ...f.entry, pullRequests: [pr] };
    const list = await collectRunsCommand({ ...f, opts: parseRunsOptions(["list", "--json"]) });
    const show = await collectRunsCommand({ ...f, opts: parseRunsOptions(["show", f.entry.name, "--json"]) });
    expect(JSON.parse(JSON.stringify(list)).runs[0].pullRequests).toEqual([pr]);
    expect(JSON.parse(JSON.stringify(show)).run.pullRequests).toEqual([pr]);
    const suffix = result && ["opened", "reopened"].includes(state) ? `, checks ${result}` : "";
    expect.soft(formatRunsCommand(list, now).split("\n")[1]).toMatch(new RegExp(`#12 ${state}${suffix}$`));
    const shown = formatRunsCommand(show, now);
    if (suffix) {
      expect.soft(shown).toContain(`checks ${result} on abcdef1 10m ago`);
      expect.soft(shown).toContain("10m ago");
    } else {
      expect.soft(shown).not.toContain("checks ");
      expect.soft(shown).not.toContain("on abcdef1");
    }
    expect(shown.includes(`${pr.url}/checks`)).toBe(Boolean(suffix) && result === "failed");
  });
  it("prints a dash for a Run with no observed pull request and ignores malformed entries", async () => {
    const f = fixture();
    f.page.runs[0] = { ...f.entry, pullRequests: [{ number: "12", url: 1 }] };
    f.page.pullRequestObservation = [{ reason: "failed" }, "nonsense"];
    const report = await collectRunsCommand({ ...f, opts: { rest: ["list"] } });
    expect(formatRunsCommand(report).split("\n").slice(1)).toEqual([
      `${f.entry.name}\t${f.entry.providerId}\tunknown\tunknown\t${f.entry.launchState}\t-`,
    ]);
  });
  it("shows the backend's selected source without a registry", async () => {
    const f = fixture();
    expect(await collectRunsCommand(f)).toMatchObject({ ok: true, runtime: f.runtime });
  });
  it.each(["ambiguous", "partial"])("refuses %s selection before runtime or mutations", async (kind) => {
    const f = fixture();
    if (kind === "ambiguous") f.page.runs.push({ ...f.entry, agentId: "other", operationId: `${f.entry.operationId}z` });
    else f.page.nextCursor = "untrusted";
    expect(await collectRunsCommand(f)).toMatchObject({ ok: false });
    // A refused name then reads only the backend's project names, to name
    // its candidates; this backend gives none, so no runtime is read.
    expect(f.requestBackend.mock.calls.map((c) => c[1].operation))
      .toEqual(kind === "ambiguous" ? ["agent_spawn.list", "projects.list"] : ["agent_spawn.list"]);
  });
  it("refuses a missing selection the backend does not manage after one read-only Agent inspection", async () => {
    const f = fixture();
    f.page.runs = [];
    f.requestBackend.mockImplementation(async (_profile, request) => ({ result: request.operation === "agent_spawn.list"
      ? f.page : { schemaVersion: 1, state: "unmanaged", agentId: request.body.agentId } }));
    expect(await collectRunsCommand(f)).toMatchObject({ ok: false, error: { code: "run_not_found" } });
    expect(f.requestBackend.mock.calls.map((call) => call[1].operation)).toEqual([
      "agent_spawn.list", "agent_runtime.projection.inspect"]);
  });
  it("opens the selected runtime without repeating spawn apply or delivering a prompt", async () => {
    const f = fixture();
    const present = vi.fn(async () => ({ state: "opened" }));
    const report = await collectRunsCommand({ ...f, opts: { rest: ["open", f.entry.name], space: "space-1" },
      resolveTarget: async () => ({ state: "requested", spaceId: "space-1", windowLabel: "main" }), present });
    expect(report.ok).toBe(true);
    expect(present).toHaveBeenCalledWith(expect.objectContaining({ currentRuntime: f.runtime }));
    expect(f.requestBackend.mock.calls.map((c) => c[1].operation)).toEqual([
      "agent_spawn.list", "agent_runtime.projection.inspect", "agent_spawn.status"]);
  });
  it("previews recovery from durable Agent identity without a client name projection", async () => {
    const f = fixture();
    const hmux = fakeHmuxJournal();
    const report = await collectRunsCommand({ ...f, opts: { rest: ["resume", f.entry.name] }, command: "hmux", run: hmux.run });
    expect(report).toMatchObject({ ok: true, recovery: { state: "preview", agentId: f.entry.agentId } });
    // Preview only asks the native journal whether the source already has a restart,
    // and Hmux whether the source's Host still answers.
    expect(hmux.calls.every((argv) => readOnlyNative(["hmux", ...argv]))).toBe(true);
    expect(hmux.calls.map(([subcommand]) => subcommand)).toContain("managed-rehost-resolve");
    expect(report.recovery.continuation.retained).toBeUndefined();
    expect(report.recovery.continuation.start).toContain(f.runtime.receipt.authority.authority.binding.sessionId);
  });
  it("retains exact recovery commands after uncertain execution without another launch", async () => {
    const f = fixture();
    const run = vi.fn(async () => ({ kind: "timeout" }));
    const report = await collectRunsCommand({ ...f, opts: { rest: ["resume", f.entry.name], confirmRestart: true },
      command: "hmux", run, settle: fakeClock() });
    expect(report).toMatchObject({ ok: false, recovery: { state: "unknown", publication: "not_requested" } });
    expect(run.mock.calls.filter(([argv]) => !readOnlyNative(argv))).toHaveLength(1);
    expect(report.recovery.continuation.retry).toContain(report.recovery.continuation.operationId);
    expect(f.requestBackend).toHaveBeenCalledTimes(2);
    const text = formatRunsCommand(report);
    expect(text).toContain("Status: dure hmux rehost status ");
    expect(text).toContain("Retry after checking status: dure hmux rehost retry ");
    expect(text.split("\n").filter((line) => line.includes(f.entry.agentId)))
      .toEqual([expect.stringMatching(/^Publish once it completed: dure hmux rehost publish /u)]);
  });
  it("restarts a running Agent between turns, and says how to restart it now while it works", async () => {
    const f = fixture();
    const hmux = fakeHmuxJournal();
    const capabilities = ["agent_runtime.hibernate", "agent_runtime.hibernate.wake_after_stop.v1"];
    const backend = { profile: { ...f.backend.profile, expected: { capabilities } } };
    f.requestBackend.mockImplementation(async (_profile, request) => {
      if (request.operation === "agent_spawn.list") return { result: f.page };
      if (request.operation === "agent_runtime.projection.inspect") return { result: f.runtime, backend: { capabilities } };
      if (request.operation === "agent_runtime.hibernate") {
        throw new BackendTransportError("backend_transport_remote_error", {
          details: { code: "agent_runtime_source_busy", reasonCode: "agent_working" } });
      }
      throw new Error(`Unexpected operation: ${request.operation}`);
    });
    const resume = (confirmRestart) => collectRunsCommand({ ...f, resolveBackend: async () => backend,
      opts: { rest: ["resume", f.entry.name], ...(confirmRestart ? { confirmRestart } : {}) },
      command: "hmux", run: hmux.run });
    const preview = await resume(false);
    expect(preview.recovery.continuation).toMatchObject({ kind: "runtime_update", expectedSourceRevision: 1 });
    expect(formatRunsCommand(preview)).toContain(`Restart between turns: dure runs resume ${f.entry.name} --confirm-restart`);
    const refused = await resume(true);
    expect(refused).toMatchObject({ ok: false,
      error: { code: "agent_runtime_source_busy", remoteCode: "agent_runtime_source_busy", reasonCode: "agent_working" },
      recovery: { state: "refused", publication: "unchanged",
        error: { code: "agent_runtime_source_busy", remoteCode: "agent_runtime_source_busy", reasonCode: "agent_working" } } });
    expect(runsCommandExitCode(refused)).toBe(2);
    expect(f.requestBackend.mock.calls.filter(([, request]) => request.operation === "agent_runtime.hibernate")
      .map(([, request]) => request.body)).toEqual([
      { schemaVersion: 1, agentId: f.entry.agentId, expectedSourceRevision: 1, wakeAfterStop: true }]);
    const text = formatRunsCommand(refused);
    expect(text).toContain("Dure didn't restart this Agent, and nothing waits to try again.");
    expect(text).toMatch(/^Restart now, stopping its current step: dure hmux rehost start /mu);
    expect(text).toMatch(/^Then publish its new session: dure hmux rehost publish /mu);
    expect(text).not.toContain("Retry after checking status");
    expect(hmux.calls.map(([subcommand]) => subcommand)).not.toContain("managed-rehost-start");
  });
  it("preserves typed backend refusal codes on dure runs actions and keeps transport codes for transport errors (#2662)", async () => {
    const f = fixture();
    const hmux = fakeHmuxJournal();
    const capabilities = ["agent_runtime.hibernate", "agent_runtime.hibernate.wake_after_stop.v1"];
    const backend = { profile: { ...f.backend.profile, expected: { capabilities } } };
    f.requestBackend.mockImplementation(async (_profile, request) => {
      if (request.operation === "agent_spawn.list") return { result: f.page };
      if (request.operation === "agent_runtime.projection.inspect") return { result: f.runtime, backend: { capabilities } };
      if (request.operation === "agent_runtime.hibernate") {
        throw new BackendTransportError("backend_transport_remote_error", {
          details: { code: "agent_runtime_source_busy", reasonCode: "agent_background_work" } });
      }
      throw new Error(`Unexpected operation: ${request.operation}`);
    });
    const busyResume = await collectRunsCommand({ ...f, resolveBackend: async () => backend,
      opts: { rest: ["resume", f.entry.name], confirmRestart: true, json: true },
      command: "hmux", run: hmux.run });
    expect(busyResume.ok).toBe(false);
    expect(busyResume.error.code).toBe("agent_runtime_source_busy");
    expect(busyResume.error.reasonCode).toBe("agent_background_work");
    expect(busyResume.recovery.error.code).toBe("agent_runtime_source_busy");

    f.requestBackend.mockImplementation(async (_profile, request) => {
      if (request.operation === "agent_spawn.list") return { result: f.page };
      if (request.operation === "agent_runtime.projection.inspect") return { result: f.runtime, backend: { capabilities } };
      if (request.operation === "agent_runtime.hibernate") {
        throw new BackendTransportError("backend_transport_unavailable");
      }
      throw new Error(`Unexpected operation: ${request.operation}`);
    });
    const transportResume = await collectRunsCommand({ ...f, resolveBackend: async () => backend,
      opts: { rest: ["resume", f.entry.name], confirmRestart: true, json: true },
      command: "hmux", run: hmux.run });
    expect(transportResume.ok).toBe(false);
    expect(transportResume.error.code).toBe("backend_transport_unavailable");
    expect(transportResume.recovery.error.code).toBe("backend_transport_unavailable");

    f.requestBackend.mockImplementation(async () => {
      throw new BackendTransportError("backend_transport_remote_error", {
        details: { code: "agent_spawn_store_busy" } });
    });
    const busyList = await collectRunsCommand({ ...f, resolveBackend: async () => backend,
      opts: { rest: ["list"], json: true } });
    expect(busyList.ok).toBe(false);
    expect(busyList.error.code).toBe("agent_spawn_store_busy");
    expect(busyList.error.remoteCode).toBe("agent_spawn_store_busy");
  });
  /** A confirmed Resume of a running Agent whose restart fails with `code`;
   * the runtime read after it is `after`. */
  const failedRestart = async (code, after) => {
    const f = fixture();
    const hmux = fakeHmuxJournal();
    const capabilities = ["agent_runtime.hibernate", "agent_runtime.hibernate.wake_after_stop.v1"];
    const backend = { profile: { ...f.backend.profile, expected: { capabilities } } };
    const operations = [];
    f.requestBackend.mockImplementation(async (_profile, request) => {
      if (request.operation === "agent_spawn.list") return { result: f.page };
      operations.push(request.operation);
      if (request.operation === "agent_runtime.projection.inspect") {
        return { result: operations.includes("agent_runtime.hibernate") ? after(f) : f.runtime, backend: { capabilities } };
      }
      if (request.operation === "agent_runtime.hibernate") {
        throw new BackendTransportError("backend_transport_remote_error", { details: { code, disposition: "retry_same" } });
      }
      throw new Error(`Unexpected operation: ${request.operation}`);
    });
    const report = await collectRunsCommand({ ...f, resolveBackend: async () => backend,
      opts: { rest: ["resume", f.entry.name], confirmRestart: true }, command: "hmux", run: hmux.run });
    return { f, report, text: formatRunsCommand(report), restarts: operations.filter((name) => name.endsWith("hibernate")).length };
  };
  const restartAt = (stage, f) => ({ schemaVersion: 1, state: "transitioning", agentId: f.entry.agentId,
    operationId: "restart-1", stage, journalRevision: 2, targetInteractionProfile: "native_cli",
    targetExecutionProfile: { kind: "provider_default" }, deferredTarget: { state: "wake_after_stop" },
    projectionContext: f.runtime.projectionContext });

  it.each([
    ["Hmux cannot confirm that the old session stopped", "agent_runtime_stop_outcome_unknown",
      "Hmux could not confirm that the old session stopped, so the restart waits for it. " +
      "Dure keeps trying on its own and finishes the restart once that session has stopped."],
    ["the runtime shows it under way", "hmux_descriptor_unavailable",
      "The restart is under way, and Dure keeps trying on its own."],
    // Only a stop that failed can leave the old provider running.
    ["the old session's stop failed", "managed_provider_stop_failed",
      "The restart is under way, and Dure keeps trying on its own. If it stays that way, the old session's provider " +
      "may still run: dure ls shows its PID, and the restart goes on once that process has ended."],
  ])("says a restart waits, and needs no retry, when %s (#3702)", async (_, code, message) => {
    const { f, report, text, restarts } = await failedRestart(code, (f) => restartAt("admitted", f));
    expect(report).toMatchObject({ ok: false, recovery: { state: "waiting", backendExecution: "admitted",
      error: { remoteCode: code, message } } });
    expect(runsCommandExitCode(report)).toBe(MANAGED_REHOST_RUNNING_EXIT_CODE);
    expect(text).toContain(message);
    expect(text).toContain(`Status: dure runtime get ${f.entry.agentId} --backend local --json`);
    expect(text).toContain("Running the restart again is not needed.");
    expect(text).not.toContain("Retry");
    expect(text).not.toContain("Restart now");
    const rehost = formatManagedRehostNamed(report.recovery);
    expect(rehost).toContain("Running the restart again is not needed.");
    expect(rehost).not.toContain("Retry");
    expect(restarts).toBe(1);
  });

  it("reports a restart done when its failure came after the backend finished it (#3702)", async () => {
    const { report } = await failedRestart("hmux_descriptor_unavailable", (f) => ({ ...f.runtime,
      receipt: { ...f.runtime.receipt, selectionRevision: f.runtime.receipt.selectionRevision + 1 } }));
    expect(report).toMatchObject({ ok: true, recovery: { state: "completed", publication: "published" } });
    expect(runsCommandExitCode(report)).toBe(0);
  });

  it.each([
    ["shows no change", (f) => f.runtime],
    ["moved to another account meanwhile", (f) => ({ ...f.runtime, receipt: { ...f.runtime.receipt,
      selectionRevision: f.runtime.receipt.selectionRevision + 1,
      executionProfile: { kind: "credential_reference", reference_id: "acc-2", credential_generation: "g-1" } } })],
  ])("keeps a failed restart unknown while the runtime %s (#3702)", async (_, after) => {
    const { report } = await failedRestart("agent_runtime_transition_conflict", after);
    expect(report).toMatchObject({ ok: false, recovery: { state: "unknown", backendExecution: "unconfirmed" } });
    expect(runsCommandExitCode(report)).toBe(2);
  });

  it.each([[2, "waiting"], [3, "unknown"]])(
    "reads the runtime again while the backend is busy with the Agent (%i timed out: %s) (#3702)", async (busy, state) => {
      let reads = 0;
      const { report } = await failedRestart("hmux_descriptor_unavailable", (f) => {
        reads += 1;
        if (reads <= busy) {
          throw new BackendTransportError("backend_transport_remote_error",
            { details: { code: "backend_request_deadline_exceeded", disposition: "retry_same" } });
        }
        return restartAt("source_stopped", f);
      });
      expect(report).toMatchObject({ ok: false, recovery: { state, error: { remoteCode: "hmux_descriptor_unavailable" } } });
      expect(reads).toBe(3);
    });

  it.each([
    ["g-1", "g-1", "under_way", "completed"],
    // The backend fills in the generation a source does not record.
    [null, "g-1", "under_way", "completed"],
    ["g-1", "g-2", "unknown", "unknown"],
  ])("knows a restart by its login (generation %s, then %s) (#3702)", (before, after, underWay, done) => {
    const login = (generation) => ({ kind: "credential_reference", reference_id: "acc-1", credential_generation: generation });
    const f = fixture();
    const source = { ...f.runtime.receipt, executionProfile: login(before) };
    const change = agentRuntimeRestartChange(source);
    expect(agentRuntimeChangeOutcome({ ...restartAt("admitted", f), targetExecutionProfile: login(after) }, change)).toBe(underWay);
    expect(agentRuntimeChangeOutcome({ ...f.runtime, receipt: { ...source, executionProfile: login(after),
      selectionRevision: source.selectionRevision + 1 } }, change)).toBe(done);
  });

  it("says a restart whose target did not start left nothing running, when only the runtime shows it (#3702)", async () => {
    const { report, text } = await failedRestart("hmux_descriptor_unavailable", (f) => restartAt("repair_required", f));
    expect(report).toMatchObject({ ok: false, recovery: { state: "failed", backendExecution: "failed" } });
    expect(text).toContain("The restart didn't start the provider, so nothing is running now.");
  });

  it("says what to fix when the restart's login failed a check of its folder, when only the runtime shows it (#2662)", async () => {
    const { text } = await failedRestart("hmux_descriptor_unavailable", (f) => ({ ...restartAt("repair_required", f),
      targetFailure: { kind: "credential_unavailable", providerCode: "provider_credential_profile_unavailable",
        check: "credential_overlay_unwritable" } }));
    expect(text).toContain("The restart didn't start the provider, so nothing is running now. " +
      "The session's account can't be used on this backend: " +
      "Dure couldn't write its settings files, so free some disk space or let the backend's user write in the " +
      "account's folder. Then run dure runs resume again.");
    expect(text).not.toContain("dure feedback");
  });

  it.each(["agent_runtime_provider_conversation_unavailable", "agent_runtime_transition_request_invalid"])(
    "reports a restart refused for its conversation (%s) as refused, with nothing stopped and no restart now", async (code) => {
      const f = fixture();
      const hmux = fakeHmuxJournal();
      const capabilities = ["agent_runtime.hibernate", "agent_runtime.hibernate.wake_after_stop.v1"];
      const backend = { profile: { ...f.backend.profile, expected: { capabilities } } };
      f.requestBackend.mockImplementation(async (_profile, request) => {
        if (request.operation === "agent_spawn.list") return { result: f.page };
        if (request.operation === "agent_runtime.projection.inspect") return { result: f.runtime, backend: { capabilities } };
        if (request.operation === "agent_runtime.hibernate") {
          throw new BackendTransportError("backend_transport_remote_error", { details: { code } });
        }
        throw new Error(`Unexpected operation: ${request.operation}`);
      });
      const refused = await collectRunsCommand({ ...f, resolveBackend: async () => backend,
        opts: { rest: ["resume", f.entry.name], confirmRestart: true }, command: "hmux", run: hmux.run });
      expect(refused).toMatchObject({ ok: false, recovery: { state: "refused", backendExecution: "refused",
        publication: "unchanged", error: { remoteCode: code } } });
      expect(runsCommandExitCode(refused)).toBe(2);
      const text = formatRunsCommand(refused);
      expect(text).toContain("Dure didn't restart this Agent.");
      expect(text).toContain("Nothing was stopped.");
      expect(text).not.toContain("Restart now");
      expect(text).not.toContain("Retry after checking status");
      expect(hmux.calls.map(([subcommand]) => subcommand)).not.toContain("managed-rehost-start");
    });
  /** A backend for a Resume Hmux refuses because `newer` wrote the
   * conversation after the Agent's own session (#2958). `owners` are bound to
   * `newer`; `boundTo` gives each one's current terminal session. */
  function laterWriter(f, { owners, boundTo = () => newerSession }) {
    const backend = { profile: { ...f.backend.profile, expected: { capabilities: [NATIVE_SESSION_RESOLVE_CAPABILITY] } } };
    const source = f.runtime.receipt.authority.authority;
    f.requestBackend.mockImplementation(async (_profile, request) => {
      if (request.operation === "agent_spawn.list") return { result: f.page };
      if (request.operation === "agent_runtime.projection.inspect") {
        const { agentId } = request.body;
        if (agentId === f.entry.agentId) return { result: f.runtime };
        const session = boundTo(agentId);
        const projectionContext = { ...f.runtime.projectionContext, agent: { ...f.runtime.projectionContext.agent, agentId } };
        return { result: { ...f.runtime, projectionContext, receipt: { ...f.runtime.receipt, agentId, authority: { ...f.runtime.receipt.authority,
          authority: { ...source, runtimeWorkspaceId: session.workspaceId,
            binding: { ...source.binding, agentId, sessionId: session.sessionId } } } } } };
      }
      if (request.operation === NATIVE_SESSION_RESOLVE_CAPABILITY) {
        return { result: { schemaVersion: 1, sessionId: request.body.sessionId, complete: true,
          agents: owners.map((agentId, index) => ({ agentId, workspaceId: "workspace-1", bindingGeneration: index + 1 })) } };
      }
      throw new Error(`Unexpected operation: ${request.operation}`);
    });
    return backend;
  }
  const newerSession = { sessionId: "session-newer", workspaceId: "workspace-newer" };
  const writerRefusal = { kind: "nonzero", stdout: JSON.stringify({ schema: "hmux-managed-rehost-v1", schemaVersion: 1,
    state: "refused", error: { code: "hmux_managed_rehost_target_conflict",
      message: "hmux_managed_rehost_target_conflict: hmux_managed_conversation_writer_conflict: provider claude " +
        `conversation is already reserved by managed session ${newerSession.workspaceId}/${newerSession.sessionId}` } }) };
  /** Hmux here, refusing any rehost for the later writer and showing that
   * writer's session as `shown` (undefined: no answer). */
  const refusingHmux = (hmux, shown) => vi.fn(async (argv) => {
    if (["managed-rehost-start", "managed-rehost-reconcile"].includes(argv[1])) return writerRefusal;
    if (argv[3] === "show" && argv[4] === newerSession.sessionId) {
      return shown ? { kind: "success", stdout: JSON.stringify(shown) } : { kind: "timeout" };
    }
    return hmux.run(argv);
  });
  // Each step names the backend when the command was given one.
  it.each([
    ["running", { health: "healthy" }, (b) => [`Open: dure runs open agent-holder${b} --space <space-id>`],
      "runs this conversation now"],
    ["ended", { health: "exited" }, (b) => [`Resume: dure runs resume agent-holder --confirm-restart${b}`],
      "Its session ended; resume that Agent instead"],
    // No answer is no proof that the session ended: never Resume alone.
    ["unknown", { health: "stale_transport" }, (b) => [`Status: dure runs show agent-holder${b}`,
      `Open: dure runs open agent-holder${b} --space <space-id>`],
    "Hmux didn't say whether that session still runs"],
    ["unknown", undefined, (b) => [`Status: dure runs show agent-holder${b}`,
      `Open: dure runs open agent-holder${b} --space <space-id>`],
    "Hmux didn't say whether that session still runs"],
  ])("leads a Resume Hmux refused for a later writer to the Agent that has the conversation (%s)",
    async (state, shown, steps, says) => {
      const f = fixture();
      // The resumed Agent itself is never its own conversation's holder.
      const backend = laterWriter(f, { owners: [f.entry.agentId, "agent-holder"] });
      const run = refusingHmux(fakeHmuxJournal(), shown);
      const refused = await collectRunsCommand({ ...f, resolveBackend: async () => backend,
        opts: { rest: ["resume", f.entry.name], confirmRestart: true }, command: "hmux", run, settle: fakeClock() });
      expect(refused).toMatchObject({ ok: false, recovery: { state: "refused", nativeExecution: "refused",
        publication: "not_requested", writer: newerSession,
        heldBy: { agentId: "agent-holder", ...newerSession, state } } });
      expect(runsCommandExitCode(refused)).toBe(2);
      // Nothing was published, and the one native call that could start anything was refused.
      expect(f.requestBackend.mock.calls.map(([, request]) => request.operation)).toEqual([
        "agent_spawn.list", "agent_runtime.projection.inspect", NATIVE_SESSION_RESOLVE_CAPABILITY,
        "agent_runtime.projection.inspect"]);
      expect(run.mock.calls.filter(([argv]) => !readOnlyNative(argv)).map(([argv]) => argv[1]))
        .toEqual(["managed-rehost-start"]);
      const text = formatRunsCommand(refused);
      expect(text).toContain(`Agent agent-holder ${state === "running" ? "runs" : "has"} this conversation now: ` +
        `its session ${newerSession.workspaceId}/${newerSession.sessionId} wrote it after this Agent's`);
      expect(text).toContain(says);
      expect(text).toContain(`${f.entry.name}: refused (native refused)`);
      expect(text).toContain(steps("").join("\n"));
      expect(text).not.toContain(state === "ended" ? "Open: " : "Resume: ");
      expect(text).not.toContain("Operation outcome is unknown");
      expect(text).not.toContain("Retry after checking status");
      // dure hmux rehost --name gives the same steps, and no command that retries.
      const named = formatManagedRehostNamed(refused.recovery, "local");
      expect(named).toContain(steps(" --backend local").join("\n"));
      expect(named).not.toContain("Retry the original request");
    });
  it("leaves a held operation refused for a later writer with nothing to finish", async () => {
    const f = fixture();
    const backend = laterWriter(f, { owners: ["agent-holder"] });
    const hmux = fakeHmuxJournal();
    const source = f.runtime.receipt.authority.authority;
    hmux.journal.set(`${source.runtimeWorkspaceId}\0${source.binding.sessionId}`,
      { operationId: "held-operation", state: "applying" });
    const run = refusingHmux(hmux, { health: "healthy" });
    const refused = await collectRunsCommand({ ...f, resolveBackend: async () => backend,
      opts: { rest: ["resume", f.entry.name], confirmRestart: true }, command: "hmux", run, settle: fakeClock() });
    expect(refused).toMatchObject({ ok: false, recovery: { state: "refused", heldBy: { agentId: "agent-holder" },
      continuation: { operationId: "held-operation" } } });
    expect(run.mock.calls.filter(([argv]) => !readOnlyNative(argv)).map(([argv]) => argv[1]))
      .toEqual(["managed-rehost-reconcile"]);
    expect(refused.recovery.continuation.finish).toBeUndefined();
    const text = formatRunsCommand(refused);
    expect(text).not.toContain("Finish");
    expect(text).not.toContain("still applying");
    expect(text).toContain("Open: dure runs open agent-holder --space <space-id>");
  });
  it("names only the session when no single Agent is bound to it now", async () => {
    // The only binding of that session is one an Agent that moved on left behind.
    const f = fixture();
    const backend = laterWriter(f, { owners: ["agent-moved"], boundTo: () => ({ sessionId: "session-later",
      workspaceId: "workspace-later" }) });
    const run = refusingHmux(fakeHmuxJournal(), { health: "healthy" });
    const refused = await collectRunsCommand({ ...f, resolveBackend: async () => backend,
      opts: { rest: ["resume", f.entry.name], confirmRestart: true }, command: "hmux", run, settle: fakeClock() });
    expect(refused).toMatchObject({ ok: false, recovery: { state: "refused", nativeExecution: "refused" } });
    expect(refused.recovery.heldBy).toBeUndefined();
    const text = formatRunsCommand(refused);
    expect(text).toContain("Another session workspace-newer/session-newer wrote this conversation after this " +
      "Agent's, so Hmux started nothing here. Find the Agent bound to it with dure ls.");
    expect(text).not.toContain("agent-moved");
    expect(text).not.toContain("Retry after checking status");
    // Another conflict of the target keeps the uncertain answer it had.
    const other = vi.fn(async (argv) => argv[1] === "managed-rehost-start"
      ? { kind: "nonzero", stdout: JSON.stringify({ schema: "hmux-managed-rehost-v1", schemaVersion: 1,
        state: "refused", error: { code: "hmux_managed_rehost_target_conflict",
          message: "hmux_managed_rehost_target_conflict: managed rehost target logical session is retired" } }) }
      : fakeHmuxJournal().run(argv));
    const unknown = await collectRunsCommand({ ...f, resolveBackend: async () => backend,
      opts: { rest: ["resume", f.entry.name], confirmRestart: true }, command: "hmux", run: other, settle: fakeClock() });
    expect(unknown).toMatchObject({ ok: false, recovery: { state: "unknown", nativeExecution: "unknown" } });
    expect(unknown.recovery.writer).toBeUndefined();
  });
  it("leads a switch and a conversation resume refused for a later writer to the Agent that has it", () => {
    const reference = { agentId: "agent-1", name: "worker", selector: "worker", backendId: "local" };
    const heldBy = { agentId: "agent-holder", ...newerSession, state: "running" };
    const error = { code: "rehost_start_nonzero", message: "Agent agent-holder runs this conversation now." };
    const restart = { ok: false, state: "refused", nativeExecution: "refused", publication: "not_requested",
      writer: newerSession, heldBy, error, continuation: { operationId: "operation-1" } };
    // A switch whose target exited, and whose restart Hmux refused: only the holder continues.
    const exited = formatRunAccountSwitch({ state: "exited", account: "work", restart, error }, reference);
    expect(exited).toContain("Open: dure runs open agent-holder --backend local --space <space-id>");
    expect(exited).not.toContain("Resume: dure runs resume worker");
    expect(formatRunAccountSwitch({ state: "exited", account: "work", error,
      restart: { ...restart, state: "unknown", writer: undefined, heldBy: undefined } }, reference))
      .toContain("Resume: dure runs resume worker --confirm-restart --backend local");
    // A resume by conversation no longer says the Agent keeps a conversation Hmux says went on.
    const resumed = formatConversationAgentResume({ providerId: "claude", conversationId: "conversation-1",
      state: "refused", agentId: "agent-1", selector: "worker", backendProfileId: "local", recovery: restart, error });
    expect(resumed).toContain("Agent: worker\n");
    expect(resumed).not.toContain("has this conversation and keeps it");
    expect(resumed).toContain("Open: dure runs open agent-holder --backend local --space <space-id>");
  });
  it("does not report a restart as finished while Hmux still applies the confirmed rehost", async () => {
    const f = fixture();
    const source = f.runtime.receipt.authority.authority;
    const pending = { schema: "hmux-managed-rehost-resolution-v1", schemaVersion: 1, state: "retry_required",
      code: "hmux_managed_rehost_retry_required",
      source: { sessionId: source.binding.sessionId, workspaceId: source.runtimeWorkspaceId } };
    const run = vi.fn(async (argv) => argv[1] === "managed-rehost-resolve"
      ? { kind: "success", stdout: JSON.stringify({ ...pending, operationId: argv[argv.indexOf("--operation-id") + 1] }) }
      : { kind: "timeout" });
    const report = await collectRunsCommand({ ...f, opts: { rest: ["resume", f.entry.name], confirmRestart: true },
      command: "hmux", run, settle: fakeClock() });
    // Still applying is not success: the binding is unpublished, so the Agent still names the retired source.
    expect(report).toMatchObject({ ok: false, error: { code: "rehost_still_running" },
      recovery: { ok: false, state: "running", nativeExecution: "running", publication: "not_requested" } });
    expect(runsCommandExitCode(report)).toBe(MANAGED_REHOST_RUNNING_EXIT_CODE);
    expect(MANAGED_REHOST_RUNNING_EXIT_CODE).not.toBe(0);
    expect(run.mock.calls.filter(([argv]) => !readOnlyNative(argv))).toHaveLength(1);
    // Publication waits for completion; nothing was published yet.
    expect(f.requestBackend).toHaveBeenCalledTimes(2);
    const text = formatRunsCommand(report);
    expect(text).toContain(`${f.entry.name}: running (native running)`);
    // Finish alone waits, publishes once and never starts another.
    expect(text.split("\n").filter((line) => line.includes(f.entry.agentId)))
      .toEqual([expect.stringMatching(/^Finish: dure hmux rehost finish /u)]);
  });
  it("reports a restart as finished once the native rehost and its binding publication complete", async () => {
    const f = fixture();
    const source = f.runtime.receipt.authority.authority;
    const run = vi.fn(async (argv) => {
      const value = (flag) => argv[argv.indexOf(flag) + 1];
      return { kind: "success", stdout: JSON.stringify({ schema: "hmux-managed-rehost-v1", schemaVersion: 1,
        operationId: value("--operation-id"), replayed: false,
        sourceStopReceipt: { sessionId: value("--session"), workspaceId: value("--workspace") },
        replacementReceipt: { sessionId: "successor-1", workspaceId: value("--workspace") } }) };
    });
    const published = { schemaVersion: 1, receipt: { ...f.runtime.receipt, selectionRevision: 2 } };
    let publication = "published";
    f.requestBackend.mockImplementation(async (_profile, request) => {
      if (request.operation === "agent_spawn.list") return { result: f.page };
      if (request.operation === "agent_runtime.projection.inspect") return { result: f.runtime };
      if (publication === "lost") throw new BackendTransportError("backend_response_lost");
      return { result: published };
    });
    const resume = () => collectRunsCommand({ ...f, opts: { rest: ["resume", f.entry.name], confirmRestart: true },
      command: "hmux", run, settle: fakeClock() });
    const finished = await resume();
    expect(finished).toMatchObject({ ok: true, recovery: { state: "completed", nativeExecution: "completed",
      publication: "published" } });
    expect(runsCommandExitCode(finished)).toBe(0);
    // Besides read-only journal lookups, the only native call admits the operation.
    expect(run.mock.calls.map(([argv]) => argv).filter((argv) => !readOnlyNative(argv))
      .map((argv) => argv.slice(0, 5))).toEqual([["hmux", "managed-rehost-start",
      "--session", source.binding.sessionId, "--workspace"]]);
    // The last step is the binding publication; without it the restart is not finished.
    publication = "lost";
    const unpublished = await resume();
    expect(unpublished).toMatchObject({ ok: false, recovery: { state: "completed", nativeExecution: "completed",
      publication: "unconfirmed" } });
    expect(runsCommandExitCode(unpublished)).toBe(2);
  });
  describe("a restart Hmux already holds", () => {
    function retainedFixture() {
      const f = fixture();
      const hmux = fakeHmuxJournal();
      const published = { schemaVersion: 1, receipt: { ...f.runtime.receipt, selectionRevision: 2 } };
      f.requestBackend.mockImplementation(async (_profile, request) => {
        if (request.operation === "agent_spawn.list") return { result: f.page };
        if (request.operation === "agent_runtime.projection.inspect") return { result: f.runtime };
        if (request.operation === "agent_runtime.native_rehost.reconcile") return { result: published };
        throw new Error(`Unexpected operation: ${request.operation}`);
      });
      const source = f.runtime.receipt.authority.authority;
      const resume = (confirmRestart) => collectRunsCommand({ ...f,
        opts: { rest: ["resume", f.entry.name], ...(confirmRestart ? { confirmRestart } : {}) },
        command: "hmux", run: hmux.run, settle: fakeClock() });
      const publications = () => f.requestBackend.mock.calls.map(([, request]) => request)
        .filter((request) => request.operation === "agent_runtime.native_rehost.reconcile");
      const native = (subcommand) => hmux.calls.filter((argv) => argv[0] === subcommand);
      return { ...f, hmux, resume, publications, native,
        sessionId: source.binding.sessionId, workspaceId: source.runtimeWorkspaceId };
    }

    it("finishes a restart that was still applying with the same command, publishing it once", async () => {
      const f = retainedFixture();
      const first = await f.resume(true);
      expect(first.recovery).toMatchObject({ state: "running", error: { code: "rehost_still_running" } });
      expect(runsCommandExitCode(first)).toBe(MANAGED_REHOST_RUNNING_EXIT_CODE);
      const operationId = first.recovery.continuation.operationId;
      expect(first.recovery.continuation.finish).toEqual(["hmux", "rehost", "finish", f.entry.agentId,
        "--from-session", f.sessionId, "--workspace", f.workspaceId, "--operation-id", operationId,
        "--confirm-restart", "--backend", "local", "--json"]);
      expect(formatRunsCommand(first)).toContain(`Finish: dure hmux rehost finish ${f.entry.agentId}`);
      // Hmux finishes applying it after the first command stopped waiting.
      f.hmux.complete();
      const finished = await f.resume(true);
      expect(finished).toMatchObject({ ok: true, recovery: { ok: true, state: "completed",
        nativeExecution: "completed", publication: "published",
        continuation: { operationId, retained: { operationId, nativeState: "completed" } } } });
      expect(runsCommandExitCode(finished)).toBe(0);
      // One admission in total; the second command only continued it.
      expect(f.native("managed-rehost-start")).toHaveLength(1);
      expect(f.native("managed-rehost-reconcile")).toEqual([["managed-rehost-reconcile", "--session", f.sessionId,
        "--workspace", f.workspaceId, "--operation-id", operationId, "--confirm-restart", "--json"]]);
      expect(f.publications().map((request) => request.body)).toEqual([{ schemaVersion: 1,
        agentId: f.entry.agentId, operationId, sourceSessionId: f.sessionId, sourceWorkspaceId: f.workspaceId }]);
    });

    it("keeps waiting on the retained operation, never a new one, while Hmux still applies it", async () => {
      const f = retainedFixture();
      const first = await f.resume(true);
      const operationId = first.recovery.continuation.operationId;
      const again = await f.resume(true);
      expect(again).toMatchObject({ ok: false, error: { code: "rehost_still_running" }, recovery: {
        state: "running", nativeExecution: "running", publication: "not_requested",
        continuation: { operationId, retained: { operationId, nativeState: "running" } } } });
      expect(runsCommandExitCode(again)).toBe(MANAGED_REHOST_RUNNING_EXIT_CODE);
      expect(f.native("managed-rehost-start")).toHaveLength(1);
      expect(f.native("managed-rehost-reconcile").map((argv) => argv[6])).toEqual([operationId]);
      expect(f.publications()).toEqual([]);
    });

    it("previews the restart in progress instead of proposing another operation", async () => {
      const f = retainedFixture();
      const operationId = (await f.resume(true)).recovery.continuation.operationId;
      const preview = await f.resume(false);
      expect(preview).toMatchObject({ ok: true, recovery: { state: "preview", nativeExecution: "not_requested",
        continuation: { operationId, retained: { operationId, nativeState: "running" } } } });
      const { continuation } = preview.recovery;
      expect(continuation.start).toEqual(continuation.retry);
      expect(continuation.retry).toEqual(["hmux", "rehost", "retry", f.sessionId, "--workspace", f.workspaceId,
        "--operation-id", operationId, "--confirm-restart", "--json"]);
      const text = formatRunsCommand(preview);
      expect(text).toContain(`Hmux is still applying a restart of this Agent (operation ${operationId})`);
      expect(text).toContain(`Finish: dure hmux rehost finish ${f.entry.agentId}`);
      expect(continuation.finish).toContain(operationId);
      expect(text).not.toContain("Start:");
      // The preview only read the journal.
      expect(f.native("managed-rehost-start")).toHaveLength(1);
      expect(f.native("managed-rehost-reconcile")).toEqual([]);
    });

    it("publishes a natively completed restart whose binding publication was lost, without rehosting again", async () => {
      const f = retainedFixture();
      const operationId = "operation-held-by-hmux";
      f.hmux.journal.set(`${f.workspaceId}\0${f.sessionId}`, { operationId, state: "completed" });
      const preview = await f.resume(false);
      expect(formatRunsCommand(preview)).toContain(
        `Hmux already restarted this Agent (operation ${operationId}), but its binding is not published yet.`);
      const finished = await f.resume(true);
      expect(finished).toMatchObject({ ok: true, recovery: { state: "completed", publication: "published",
        receipt: { operationId, replayed: true } } });
      // A finished restart leaves nothing to run.
      expect(formatRunsCommand(finished)).not.toContain("dure ");
      expect(f.native("managed-rehost-start")).toEqual([]);
      expect(f.publications().map((request) => request.body.operationId)).toEqual([operationId]);
    });

    it("refuses an operation it cannot match to this exact source instead of starting another", async () => {
      const f = retainedFixture();
      // Latest-successor resolution names a pending operation that does not belong to this source.
      f.hmux.run.mockImplementationOnce(async () => ({ kind: "success", stdout: JSON.stringify({
        schema: "hmux-managed-rehost-resolution-v1", schemaVersion: 1, state: "retry_required",
        code: "hmux_managed_rehost_retry_required", operationId: "later-operation",
        source: { sessionId: f.sessionId, workspaceId: f.workspaceId } }) }));
      const report = await f.resume(true);
      expect(report).toMatchObject({ ok: false, error: { code: "rehost_source_operation_unconfirmed" } });
      expect(report.error.message).toContain("later-operation");
      expect(runsCommandExitCode(report)).toBe(2);
      expect(f.native("managed-rehost-start")).toEqual([]);
      expect(f.native("managed-rehost-reconcile")).toEqual([]);
      expect(f.publications()).toEqual([]);
    });
  });
  describe("after a reboot ended the Agent's Hmux Host", () => {
    /**
     * Hmux as it behaves after a reboot: the selected session's Host is gone,
     * so a rehost that has to ask it for its conversation cannot connect, and
     * one carrying the conversation behind the Host-absence fence succeeds.
     */
    function rebootFixture({ conversation = "conversation-before-reboot", health = "stale_transport",
      capabilities = ["managed_rehost_host_absent_start_v1"] } = {}) {
      const f = fixture();
      const source = f.runtime.receipt.authority.authority;
      Object.assign(source, { hostInstanceId: "host-before-reboot", terminalEpoch: "terminal-before-reboot" });
      if (conversation) source.binding.providerConversationId = conversation;
      const started = [];
      const run = vi.fn(async (argv) => {
        const value = (flag) => argv[argv.indexOf(flag) + 1];
        if (argv[1] === "managed-rehost-resolve") {
          return { kind: "success", stdout: JSON.stringify({ schema: "hmux-managed-rehost-resolution-v1",
            schemaVersion: 1, state: "not_found", source: { sessionId: value("--session"), workspaceId: value("--workspace") } }) };
        }
        if (argv[1] === "capabilities") return { kind: "success", stdout: JSON.stringify({ schemaVersion: 1, capabilities }) };
        if (argv[2] === "session" && argv[3] === "show") {
          if (health === "missing") {
            return { kind: "nonzero", code: 1, stdout: "", stderr: `hmux: error: Hmux session "${argv[4]}" was not ` +
              `found in workspace "${value("--workspace")}"\n` };
          }
          return { kind: "success", stdout: JSON.stringify({ health,
            host_instance_id: "host-before-reboot", terminal_epoch: "terminal-before-reboot" }) };
        }
        if (argv[1] === "managed-rehost-start") {
          started.push(argv);
          if (!argv.includes("--require-host-absent") || value("--expected-conversation") !== conversation) {
            return { kind: "nonzero", stderr: "hmux: error: hmux_managed_rehost_unavailable: source conversation " +
              "handshake failed: connect to Hmux Host failed: Connection refused (os error 61)" };
          }
          return { kind: "success", stdout: JSON.stringify({ schema: "hmux-managed-rehost-v1", schemaVersion: 1,
            operationId: value("--operation-id"), replayed: false,
            sourceStopReceipt: { sessionId: value("--session"), workspaceId: value("--workspace") },
            replacementReceipt: { sessionId: "session-after-reboot", workspaceId: value("--workspace") } }) };
        }
        throw new Error(`Unexpected native command: ${argv.join(" ")}`);
      });
      const published = { schemaVersion: 1, receipt: { ...f.runtime.receipt, selectionRevision: 2 } };
      f.requestBackend.mockImplementation(async (_profile, request) => {
        if (request.operation === "agent_spawn.list") return { result: f.page };
        if (request.operation === "agent_runtime.projection.inspect") return { result: f.runtime };
        if (request.operation === "agent_runtime.native_rehost.reconcile") return { result: published };
        throw new Error(`Unexpected operation: ${request.operation}`);
      });
      const resume = (confirmRestart) => collectRunsCommand({ ...f,
        opts: { rest: ["resume", f.entry.name], ...(confirmRestart ? { confirmRestart } : {}) },
        command: "hmux", run, settle: fakeClock() });
      return { ...f, run, started, resume };
    }

    it("refuses a shutdown provider by agent name before rehosting", async () => {
      const f = rebootFixture();
      f.runtime.receipt.providerId = "codebuff";
      f.runtime.projectionContext.agent.providerId = "codebuff";
      f.entry.providerId = "codebuff";
      const report = await f.resume(true);
      expect(f.started).toEqual([]);
      expect(report.ok).toBe(false);
      expect(formatRunsCommand(report)).toBe("Codebuff shut down on December 1, 2026. Choose another agent.");
      const shown = await collectRunsCommand({ ...f, opts: { rest: ["show", f.entry.name] } });
      expect(formatRunsCommand(shown)).not.toContain("Recover:");
      expect(formatRunsCommand(shown)).toContain("Codebuff shut down on December 1, 2026. Choose another agent.");
    });

    it("resumes the saved conversation behind the Host-absence fence instead of dialing the dead Host", async () => {
      const f = rebootFixture();
      const report = await f.resume(true);
      expect(report).toMatchObject({ ok: true, recovery: { state: "completed", nativeExecution: "completed",
        publication: "published" } });
      expect(f.started).toHaveLength(1);
      expect(f.started[0]).toContain("--require-host-absent");
      expect(f.started[0][f.started[0].indexOf("--expected-conversation") + 1]).toBe("conversation-before-reboot");
    });

    it("observes the gone Host through the CLI's own native runner, as dure runs resume calls it", async () => {
      // The CLI passes no runner, so this Hmux is a real executable on disk.
      const root = mkdtempSync(join(tmpdir(), "dure-runs-reboot."));
      const log = join(root, "argv.jsonl");
      const hmux = join(root, "hmux");
      writeFileSync(hmux, `#!/usr/bin/env node
const args = process.argv.slice(2);
require("node:fs").appendFileSync(${JSON.stringify(log)}, JSON.stringify(args) + "\\n");
const value = (flag) => args[args.indexOf(flag) + 1];
const source = { sessionId: value("--session"), workspaceId: value("--workspace") };
const print = (body) => process.stdout.write(JSON.stringify(body));
if (args[0] === "capabilities") print({ schemaVersion: 1, capabilities: ["managed_rehost_host_absent_start_v1"] });
else if (args[0] === "managed-rehost-resolve") print({ schema: "hmux-managed-rehost-resolution-v1", schemaVersion: 1, state: "not_found", source });
else if (args[1] === "session" && args[2] === "show") print({ health: "stale_transport", host_instance_id: "host-before-reboot", terminal_epoch: "terminal-before-reboot" });
else if (args[0] === "managed-rehost-start" && args.includes("--require-host-absent")) print({ schema: "hmux-managed-rehost-v1", schemaVersion: 1, operationId: value("--operation-id"), replayed: false, sourceStopReceipt: source, replacementReceipt: { sessionId: "session-after-reboot", workspaceId: source.workspaceId } });
else { process.stderr.write("hmux: error: hmux_managed_rehost_unavailable: source conversation handshake failed: connect to Hmux Host failed: Connection refused (os error 61)\\n"); process.exitCode = 1; }
`, { mode: 0o700 });
      // No control-plane preflight or runtime override reaches this Hmux.
      vi.stubEnv("DURE_CONTROL_PLANE_BIN", join(root, "absent-control-plane"));
      vi.stubEnv("DURE_HMUX_RUNTIME_BIN", "");
      try {
        const { run: _injected, ...f } = rebootFixture();
        const resume = (confirmRestart) => collectRunsCommand({ ...f, command: hmux,
          opts: { rest: ["resume", f.entry.name], ...(confirmRestart ? { confirmRestart } : {}) } });
        expect(await resume(false)).toMatchObject({ ok: true, recovery: { state: "preview",
          continuation: { sourceHost: "absent", expectedConversationId: "conversation-before-reboot" } } });
        expect(await resume(true)).toMatchObject({ ok: true, recovery: { state: "completed",
          nativeExecution: "completed", publication: "published" } });
        const started = readFileSync(log, "utf8").trim().split("\n").map((line) => JSON.parse(line))
          .filter((args) => args[0] === "managed-rehost-start");
        expect(started).toHaveLength(1);
        expect(started[0]).toEqual(expect.arrayContaining(["--require-host-absent", "--expected-conversation",
          "conversation-before-reboot"]));
      } finally {
        vi.unstubAllEnvs();
        rmSync(root, { recursive: true, force: true });
      }
    });

    it("says in the preview that the Host is gone and which conversation resumes, with the same operation", async () => {
      const f = rebootFixture();
      const preview = await f.resume(false);
      expect(preview).toMatchObject({ ok: true, recovery: { state: "preview",
        continuation: { sourceHost: "absent", expectedConversationId: "conversation-before-reboot" } } });
      expect(f.started).toEqual([]);
      expect(formatRunsCommand(preview)).toContain("conversation-before-reboot");
      const confirmed = await f.resume(true);
      expect(f.started[0][f.started[0].indexOf("--operation-id") + 1]).toBe(preview.recovery.continuation.operationId);
      expect(confirmed.recovery.operationId ?? confirmed.recovery.continuation.operationId)
        .toBe(preview.recovery.continuation.operationId);
    });

    it("refuses in the preview when the Host is gone and no conversation ID was saved", async () => {
      const f = rebootFixture({ conversation: null });
      for (const confirmRestart of [false, true]) {
        const report = await f.resume(confirmRestart);
        expect(report).toMatchObject({ ok: false, error: { code: "rehost_conversation_unknown" } });
      }
      expect(f.started).toEqual([]);
    });

    it("refuses in the preview, naming the conversation to continue, when Hmux has no record of the session", async () => {
      const f = rebootFixture({ health: "missing" });
      for (const confirmRestart of [false, true]) {
        const report = await f.resume(confirmRestart);
        expect(report).toMatchObject({ ok: false, error: { code: "rehost_source_session_missing" } });
        const { agent, project } = f.runtime.projectionContext;
        expect(report.error.message).toContain("dure runs resume --conversation conversation-before-reboot " +
          `--provider ${agent.providerId} --new-agent --project ${project.projectId}`);
      }
      expect(f.started).toEqual([]);
    });

    it("refuses instead of starting when the runtime cannot prove the Host is gone", async () => {
      const f = rebootFixture({ capabilities: [] });
      const report = await f.resume(true);
      expect(report).toMatchObject({ ok: false, error: { code: "rehost_runtime_update_required" } });
      expect(f.started).toEqual([]);
    });

    it("keeps asking a running Host for its own conversation", async () => {
      const f = rebootFixture({ health: "healthy" });
      const preview = await f.resume(false);
      expect(preview.recovery.continuation.sourceHost).toBe("running");
      await f.resume(true);
      expect(f.started[0]).not.toContain("--require-host-absent");
      expect(f.started[0]).not.toContain("--expected-conversation");
    });
  });

  it("uses a published successor, and refuses incomplete or unrelated current authority", () => {
    const f = fixture();
    const report = { kind: "dure.agent_spawn.status", receipt: f.receipt };
    const source = f.runtime.receipt.authority.authority;
    source.binding.sessionId = "successor-session";
    source.hostInstanceId = "successor-host";
    f.runtime.receipt.launchIdempotencyKey = "rehost-successor";
    f.runtime.receipt.providerConversationRef = "continued-conversation";
    expect(currentRunPresentationPlan(report, f.runtime)).toMatchObject({
      runtimeGeneration: { sessionId: "successor-session", hostInstanceId: "successor-host" },
      launchIdempotencyKey: "rehost-successor", providerConversationRef: "continued-conversation" });
    delete f.runtime.receipt.launchIdempotencyKey;
    expect(() => currentRunPresentationPlan(report, f.runtime)).toThrow();
    f.runtime.receipt.launchIdempotencyKey = "rehost-successor";
    source.binding.agentId = "another-agent";
    expect(() => currentRunPresentationPlan(report, f.runtime)).toThrow();
  });

  /** The app request `runs open` sends for a Run with its backend's current runtime. */
  function currentRequest({ receipt, runtime }) {
    const { plan } = receipt;
    Object.assign(runtime.receipt, { agentId: plan.agentId, providerId: plan.request.providerId });
    Object.assign(runtime.projectionContext.agent, { agentId: plan.agentId, providerId: plan.request.providerId,
      workspaceId: plan.workspaceId });
    runtime.projectionContext.workspace = { ...runtime.projectionContext.workspace, workspaceId: plan.workspaceId,
      projectId: plan.authority.projectId, rootPath: "/repo" };
    return runPresentationRequest({ report: { receipt }, currentRuntime: runtime,
      target: { state: "background" }, profile: { id: "local", transport: { kind: "local" } } });
  }

  it("opens a terminal or Chat Run with the account and permission mode it has now (#2905)", () => {
    const now = { selectionRevision: 2, permissionMode: "plan",
      executionProfile: { kind: "credential_reference", reference_id: "work", credential_generation: "generation-2" } };
    // A terminal account switch restarts the agent on a new Session; a Chat keeps its interaction session.
    const terminal = fixture();
    Object.assign(terminal.runtime.receipt, now, { launchIdempotencyKey: "switch-launch" });
    const source = terminal.runtime.receipt.authority.authority;
    source.binding.sessionId = "session-after-switch";
    source.hostInstanceId = "host-after-switch";
    const chat = fixture();
    chat.receipt = succeededStructuredReceipt();
    const binding = chat.receipt.completed.find((stage) => stage.stage === "structured_launch").evidence.binding;
    Object.assign(chat.runtime.receipt, now, { authority: { interactionProfile: "structured_protocol",
      binding: { ...binding, executionProfile: now.executionProfile } } });
    const bodies = [terminal, chat].map(currentRequest);
    for (const body of bodies) {
      expect(body).toMatchObject({ permissionMode: "plan", executionProfile: now.executionProfile });
    }
    expect(bodies[0]).toMatchObject({ sessionId: "session-after-switch", launchIdempotencyKey: "switch-launch",
      generation: { hostInstanceId: "host-after-switch" } });
    expect(bodies[1]).toMatchObject({ interactionSessionId: binding.interactionSessionId });
  });

  it("opens a Run that switched between terminal and Chat as the kind it is now (#2905)", () => {
    const toChat = fixture();
    const { plan } = toChat.receipt;
    toChat.runtime.receipt.authority = { interactionProfile: "structured_protocol", binding: {
      agentId: plan.agentId, providerId: plan.request.providerId, interactionSessionId: "interaction-after-switch" } };
    expect(currentRequest(toChat)).toMatchObject({ interactionProfile: "structured_protocol",
      operationId: toChat.receipt.operationId, interactionSessionId: "interaction-after-switch" });

    const toTerminal = fixture();
    toTerminal.receipt = succeededStructuredReceipt();
    toTerminal.runtime.receipt.launchIdempotencyKey = "switch-launch";
    toTerminal.runtime.receipt.authority.authority.binding.sessionId = "session-after-switch";
    const body = currentRequest(toTerminal);
    expect(body).toMatchObject({ runtime: "hmux_managed_v1", operationId: toTerminal.receipt.operationId,
      sessionId: "session-after-switch", launchIdempotencyKey: "switch-launch" });
    // A Chat Run had no prepared Session; the app derives it from the operation.
    expect(body.preparedSessionId).toBeUndefined();
  });
});

describe("Run account switching", () => {
  /** `agentRan`: whether the backend says an agent ran on the "work" login;
   * undefined for a backend that predates the list. `policy`: the provider's
   * recovery policy. */
  function accountFixture(provider = "claude", kind = "local", mode = "native_cli", { agentRan, policy = null } = {}) {
    const f = fixture();
    f.entry.providerId = provider;
    f.runtime.receipt.providerId = provider;
    f.runtime.projectionContext.agent.providerId = provider;
    f.runtime.receipt.providerConversationRef = "conversation-1";
    f.runtime.receipt.authority.interactionProfile = mode;
    f.backend.profile.transport.kind = kind;
    // As a current backend: it keeps a change for its Agent's rest (#3902).
    f.backend.profile.expected = { capabilities: [AT_REST] };
    const profile = { schemaVersion: 1, providerId: provider, referenceId: "work",
      credentialGeneration: "generation-2" };
    f.requestBackend.mockImplementation(async (_backend, request) => {
      if (request.operation === "agent_spawn.list") return { result: f.page };
      if (request.operation === "agent_runtime.projection.inspect") return { result: f.runtime };
      if (request.operation === "provider_recovery.get") return { result: { schemaVersion: 1, profiles: [profile], policy,
        ownConversations: [], ...(agentRan === undefined ? {} : { agentRan: agentRan ? [profile] : [] }) } };
      // As the backend's admission: a source already on the target login is
      // kept with its own selection; anything else selects the next revision.
      if (request.operation === "agent_runtime.transition") return { result: { schemaVersion: 1,
        receipt: sameAgentExecutionProfile(f.runtime.receipt.executionProfile, request.body.targetExecutionProfile)
          ? f.runtime.receipt
          : { ...f.runtime.receipt, selectionRevision: 2, executionProfile: request.body.targetExecutionProfile } } };
      throw new Error(`Unexpected operation ${request.operation}`);
    });
    return { ...f, profile, opts: { rest: ["switch-account", f.entry.name], account: "work" } };
  }

  it.each([
    ["resume", ["--confirm-restart"]],
    ["resume", []],
    ["switch-account", ["--account", "work"]],
    ["switch-account", ["--account", "work", "--confirm-restart", "--when-idle"]],
    ["show", []],
  ])("%s %j identifies a superseded Run without attributing or restarting its holder's work", async (action, args) => {
    const f = accountFixture();
    const holder = { agentId: "agent-current", name: "Current worker" };
    f.runtime.supersededBy = holder;
    f.backend.profile.expected.capabilities.push("agent_runtime.turn_model.list.v1");
    const request = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, asked) => asked.operation === "agent_runtime.turn_model.list"
      ? { result: { agents: [{ agentId: f.entry.agentId, latestTurn: { model: "opus", atMs: 100 } }] } }
      : request(profile, asked));
    const hmux = fakeHmuxJournal();
    const opts = parseRunsOptions([action, f.entry.agentId, ...args, "--json"]);
    const report = await collectRunsCommand({ ...f, opts, command: "hmux", run: hmux.run, settle: fakeClock() });
    const json = JSON.parse(JSON.stringify(report));
    expect(json.ok).toBe(action === "show");
    expect(json.supersededBy).toEqual(holder);
    if (action !== "show") {
      expect(json.error.code).toBe("conversation_session_running");
      expect(runsCommandExitCode(report)).toBe(2);
    }
    expect(json).not.toHaveProperty("turnModel");
    expect(JSON.stringify(json)).not.toMatch(/--confirm-restart|--when-idle/);
    const text = formatRunsCommand(report);
    expect(text).toMatch(/superseded/i);
    expect(text).toContain("Current worker");
    expect(text).toContain("agent-current");
    expect(text).not.toMatch(/latest turn|Apply restarts|--confirm-restart|--when-idle|Recover:|Switch account:/);
    expect(operations(f)).toEqual(["agent_spawn.list", "agent_runtime.projection.inspect"]);
    expect(hmux.calls).toEqual([]);
  });

  it("a refused idle switch never offers the wait it already tried", async () => {
    const f = accountFixture();
    const request = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, asked) => {
      if (asked.operation !== "agent_runtime.transition") return request(profile, asked);
      throw new BackendTransportError("backend_transport_remote_error", {
        details: { code: "hmux_descriptor_unavailable", disposition: "retry_same" },
      });
    });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(report.accountSwitch).toMatchObject({ state: "refused", error: { code: "hmux_descriptor_unavailable" } });
    expect(formatRunsCommand(report)).not.toContain("--when-idle");
    expect(JSON.stringify(report)).not.toContain("--when-idle");
    expect(formatRunsCommand(report)).toContain("dure runs show");
  });

  it("retries only the individual switch requests refused at admission under concurrent load", async () => {
    const outcomes = await Promise.all(Array.from({ length: 8 }, async (_, index) => {
      const f = accountFixture();
      const request = f.requestBackend.getMockImplementation();
      const refused = ["agent_spawn.list", "agent_runtime.projection.inspect", "provider_recovery.get",
        "agent_runtime.transition"][index % 4];
      let first;
      let changes = 0;
      const pause = vi.fn(async () => {});
      f.requestBackend.mockImplementation(async (profile, asked) => {
        if (asked.operation === refused && !first) {
          first = asked;
          throw new BackendTransportError("backend_transport_remote_error", {
            details: { code: "backend_busy", disposition: "retry_same" },
          });
        }
        if (asked.operation === "agent_runtime.transition") changes++;
        return request(profile, asked);
      });
      const report = await collectRunsCommand({ ...f, pause, opts: { ...f.opts, confirmRestart: true } });
      expect(report.ok).toBe(true);
      expect(pause.mock.calls).toEqual([[250]]);
      expect(f.requestBackend.mock.calls.filter(([, asked]) => asked.operation === refused).map(([, asked]) => asked))
        .toEqual([first, first]);
      return changes;
    }));
    expect(outcomes).toEqual(Array(8).fill(1));
  });

  it("spends admission pauses inside the idle switch's deadline", async () => {
    const f = accountFixture();
    const request = f.requestBackend.getMockImplementation();
    const deadlines = [];
    let time = 0;
    f.requestBackend.mockImplementation(async (profile, asked) => {
      if (asked.operation === "agent_runtime.transition") {
        deadlines.push(asked.body.atRest.withinMs);
        if (deadlines.length === 1) throw new BackendTransportError("backend_transport_remote_error", {
          details: { code: "backend_busy", disposition: "retry_same" },
        });
      }
      return request(profile, asked);
    });
    const report = await collectRunsCommand({ ...f, now: () => time, pause: async (ms) => { time += ms; },
      opts: { ...f.opts, confirmRestart: true, whenIdle: true, timeout: "60" } });
    expect(report.ok).toBe(true);
    expect(deadlines).toEqual([60_000, 59_750]);
  });

  it.each(["backend_busy", "backend_request_deadline_exceeded"])("bounds switch admission retries for %s", async (code) => {
    const f = accountFixture();
    const request = f.requestBackend.getMockImplementation();
    const pause = vi.fn(async () => {});
    f.requestBackend.mockImplementation(async (profile, asked) => {
      if (asked.operation !== "agent_runtime.transition") return request(profile, asked);
      throw new BackendTransportError("backend_transport_remote_error", { details: { code, disposition: "retry_same" } });
    });
    const report = await collectRunsCommand({ ...f, pause, opts: { ...f.opts, confirmRestart: true } });
    expect(report.ok).toBe(false);
    const pauses = code === "backend_busy" ? [250, 1000, 3000] : [];
    expect(pause.mock.calls.flat()).toEqual(pauses);
    expect(operations(f).filter((operation) => operation === "agent_runtime.transition")).toHaveLength(1 + pauses.length);
  });

  function pendingSwitchFixture(mode) {
    const f = accountFixture("claude", "local", mode);
    const lookup = "agent_runtime.native_session.resolve.v1";
    f.backend.profile.expected = { capabilities: [lookup, "agent_runtime.transition.keep_current_login.v1"] };
    const pending = { schemaVersion: 1, state: "transitioning", agentId: f.entry.agentId,
      projectionContext: f.runtime.projectionContext, operationId: "pending-home", stage: "admitted", journalRevision: 1,
      providerConversationRef: "conversation-1", targetInteractionProfile: mode,
      targetExecutionProfile: { kind: "credential_reference", reference_id: "home", credential_generation: "gen-home" } };
    const launch = { model: null, effort: null, permissionMode: "default" };
    const intent = { ...pending, state: "admitted", sourceSelectionRevision: 1, sourceInteractionProfile: mode,
      sourceExecutionProfile: { kind: "provider_default" }, sourceLaunchSelection: launch, targetLaunchSelection: launch };
    const answer = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, request) => {
      if (request.operation === "agent_runtime.projection.inspect") return { result: pending };
      if (request.operation === lookup) return { result: { schemaVersion: 1, sessionId: "source-session", complete: true,
        agents: [{ agentId: f.entry.agentId, workspaceId: "workspace-1", bindingGeneration: 1 }] } };
      if (request.operation === "agent_runtime.repair_intent.inspect.v1") {
        expect(request.body).toEqual({ schemaVersion: 1, agentId: f.entry.agentId,
          operationId: pending.operationId, expectedJournalRevision: pending.journalRevision });
        return { result: intent };
      }
      return answer(profile, request);
    });
    return { f, lookup, pending, intent, launch };
  }

  it.each(["native_cli", "structured_protocol"])("keeps the current login only for the previewed %s switch", async (mode) => {
    const { f, pending, intent } = pendingSwitchFixture(mode);
    const preview = await collectRunsCommand({ ...f, opts: { ...f.opts, account: "default" } });
    expect(formatRunsCommand(preview)).toContain("This cancels the pending switch to home. The Agent stays on default and doesn't restart.");
    expect(formatRunsCommand(preview)).not.toContain("Apply restarts");
    const args = preview.accountSwitch.continuation.start.slice(1);
    const opts = parseRunsOptions(args);
    expect(() => parseRunsOptions([...args, "--confirm-restart"])).toThrow();
    expect(() => parseRunsOptions(args.filter((item) => item !== "--expected-operation-id"))).toThrow();
    const apply = () => collectRunsCommand({ ...f, opts });
    pending.operationId = intent.operationId = "newer";
    const stale = await apply();
    expect(stale.ok).toBe(false);
    expect(formatRunsCommand(stale)).toContain("The pending switch changed since the preview.");
    expect(formatRunsCommand(stale)).toContain("Preview: dure runs switch-account ");
    expect(formatRunsCommand(stale)).not.toContain("--expected-operation-id");
    pending.operationId = intent.operationId = "pending-home";
    pending.journalRevision = intent.journalRevision = 2;
    expect((await apply()).ok).toBe(false);
    pending.journalRevision = intent.journalRevision = 1;
    expect(operations(f)).not.toContain("agent_runtime.transition");
    const kept = await apply();
    expect(kept.accountSwitch).toMatchObject({ state: "unchanged", execution: "completed", cancels: "home" });
    expect(formatRunsCommand(kept)).toContain("Canceled the pending switch to home.");
    const changes = f.requestBackend.mock.calls.filter(([, r]) => r.operation === "agent_runtime.transition");
    expect(changes).toHaveLength(1);
    expect(changes[0][1].body).toMatchObject({ expectedSourceRevision: 1, expectedOperationId: pending.operationId,
      expectedJournalRevision: 1, targetInteractionProfile: mode, targetExecutionProfile: { kind: "provider_default" } });
    // Only a backend that says it keeps the login gets the request.
    expect(changes[0][1].requiredCapabilities).toEqual(["agent_runtime.transition",
      "agent_runtime.transition.keep_current_login.v1"]);
    f.runtime.receipt.providerConversationRef = "different";
    const mismatch = await apply();
    expect(mismatch.error.code).toBe("account_switch_receipt_mismatch");
    expect(formatRunsCommand(mismatch)).toContain("See where it stands with dure runs show ");
  });

  it("says a backend that predates keeping the current login needs an update, and sends nothing", async () => {
    const { f } = pendingSwitchFixture("native_cli");
    const preview = await collectRunsCommand({ ...f, opts: { ...f.opts, account: "default" } });
    const opts = parseRunsOptions(preview.accountSwitch.continuation.start.slice(1));
    f.backend.profile.expected.capabilities = ["agent_runtime.native_session.resolve.v1"];
    for (const report of [await collectRunsCommand({ ...f, opts: { ...f.opts, account: "default" } }),
      await collectRunsCommand({ ...f, opts })]) {
      expect(report.ok).toBe(false);
      const text = formatRunsCommand(report);
      expect(text).toContain(`Backend ${f.backend.profile.id} is too old to keep the current login while a switch waits.`);
      expect(text).toContain("The switch to home is still pending.");
      expect(text).not.toContain("Apply:");
      expect(text).not.toContain("This cancels");
    }
    expect(operations(f)).not.toContain("agent_runtime.transition");
  });

  it.each(["native_cli", "structured_protocol"])("previews and confirms a new account over an admitted %s switch", async (mode) => {
    const { f, lookup, pending, intent, launch } = pendingSwitchFixture(mode);
    const preview = await collectRunsCommand(f);
    expect(preview.accountSwitch).toMatchObject({ state: "preview", source: "running", conversationId: "conversation-1" });
    expect(formatRunsCommand(preview)).toContain("This replaces the pending switch to home.");
    expect(operations(f)).not.toContain("agent_runtime.transition");
    const confirm = () => collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    intent.operationId = "another";
    expect((await confirm()).ok).toBe(false);
    expect(operations(f)).not.toContain("agent_runtime.transition");
    intent.operationId = pending.operationId;
    intent.targetLaunchSelection = { ...launch, model: "different" };
    expect((await confirm()).ok).toBe(false);
    intent.targetLaunchSelection = launch;
    const current = await collectRunsCommand({ ...f, opts: { ...f.opts, account: "default", confirmRestart: true } });
    expect(current.error.message).toContain("The switch to home is still pending.");
    const environment = mode === "native_cli" ? { HMUX_SESSION_ID: "source-session", HMUX_WORKSPACE_ID: "workspace-1" }
      : { DURE_AGENT_ID: f.entry.agentId };
    // A switch that is under way holds the Agent, and none waits beside it:
    // --when-idle asks once (also from inside the Agent), and a busy session
    // is said as it is (#3902, #4644).
    const answer = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, request) => {
      if (request.operation !== "agent_runtime.transition") return answer(profile, request);
      throw new BackendTransportError("backend_transport_remote_error", { details: {
        code: "agent_runtime_source_busy", disposition: "retry_same", reasonCode: "agent_working" } });
    });
    const selfBusy = await collectRunsCommand({ ...f, environment, errorOutput: () => {},
      opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(selfBusy.accountSwitch).toMatchObject({ state: "refused", asksOnce: true, fromSelf: true,
      error: { remoteCode: "agent_runtime_source_busy" } });
    if (mode === "native_cli") {
      expect(f.requestBackend.mock.calls.find(([, r]) => r.operation === lookup)[1].body)
        .toEqual({ schemaVersion: 1, sessionId: "source-session", workspaceId: "workspace-1" });
    }
    f.requestBackend.mockClear();
    const busy = await collectRunsCommand({ ...f, environment: {}, errorOutput: () => {},
      opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(busy.accountSwitch).toMatchObject({ state: "refused", asksOnce: true, error: { remoteCode: "agent_runtime_source_busy" } });
    expect(busy.accountSwitch).not.toHaveProperty("waited");
    expect(runsCommandExitCode(busy)).toBe(2);
    expect(f.requestBackend.mock.calls.filter(([, r]) => r.operation === "agent_runtime.transition")).toHaveLength(1);
    expect(f.requestBackend.mock.calls.find(([, r]) => r.operation === "agent_runtime.transition")[1].body).not.toHaveProperty("atRest");
    expect(formatRunsCommand(busy)).toContain("--when-idle asked once: another switch is under way for this Agent, and none can wait beside it.");
    expect(formatRunsCommand(busy)).not.toContain("Or wait and switch as soon as it is idle");
    // Canceling the switch that holds the Agent is the person's: the preview that does it is named.
    expect(formatRunsCommand(busy)).toMatch(/To have this one wait, cancel that one first\. Its preview: dure runs switch-account \S+ --account default --backend \S+/);
    f.requestBackend.mockImplementation(answer);
    f.requestBackend.mockClear();
    expect((await confirm()).accountSwitch).toMatchObject({ state: "completed", account: "work" });
    const changes = f.requestBackend.mock.calls.filter(([, r]) => r.operation === "agent_runtime.transition");
    expect(changes).toHaveLength(1);
    expect(changes[0][1].body).toMatchObject({ expectedSourceRevision: 1, targetInteractionProfile: mode,
      targetExecutionProfile: { reference_id: "work", credential_generation: "generation-2" } });
  });

  it("--when-idle waits after all once its busy answer ended the switch that held the Agent (#3902)", async () => {
    const { f } = pendingSwitchFixture("native_cli");
    f.backend.profile.expected.capabilities.push(AT_REST);
    const held = f.requestBackend.getMockImplementation();
    const clock = fakeClock();
    let ended = false;
    // The session looked idle, so this switch replaced the one that held the
    // Agent, and its stop then found the session at work: both ended there,
    // seven seconds on, and the Agent runs as before.
    f.requestBackend.mockImplementation(async (profile, r) => {
      if (ended && r.operation === "agent_runtime.projection.inspect") return { result: f.runtime };
      if (ended || r.operation !== "agent_runtime.transition") return held(profile, r);
      ended = true;
      await clock.sleep(7_000);
      throw new BackendTransportError("backend_transport_remote_error", { details: {
        code: "agent_runtime_source_retained", disposition: "terminal", reasonCode: "agent_working" } });
    });
    const kept = keepsForRest(f);
    const pause = async (ms) => { await clock.sleep(ms); kept.rests(); };
    const report = await collectRunsCommand({ ...f, now: clock.now, pause, errorOutput: () => {}, environment: {},
      opts: { ...f.opts, confirmRestart: true, whenIdle: true, timeout: "60" } });
    // Both asks and all the time count, and the command to run again keeps the whole timeout.
    expect(report).toMatchObject({ ok: true, accountSwitch: { state: "completed", account: "work",
      waited: { outcome: "answered", tries: 2, waitedMs: 7_000 + 2_000 } } });
    expect(report.accountSwitch.continuation.start).toEqual(expect.arrayContaining(["--timeout", "60"]));
    expect(report.accountSwitch).not.toHaveProperty("asksOnce");
    expect(runsCommandExitCode(report)).toBe(0);
    // Asked once without a wait, then once for the backend to keep, for the time that is left.
    const changes = f.requestBackend.mock.calls.filter(([, r]) => r.operation === "agent_runtime.transition")
      .map(([, r]) => r.body);
    expect(changes).toHaveLength(2);
    expect(changes[0]).not.toHaveProperty("atRest");
    expect(changes[1].atRest.withinMs).toBe(60_000 - 7_000);
  });

  it("--when-idle names no switch to cancel once a kept source's answer ended the one that held the Agent (#3902)", async () => {
    const { f } = pendingSwitchFixture("native_cli");
    f.backend.profile.expected.capabilities.push(AT_REST);
    const held = f.requestBackend.getMockImplementation();
    const stop = new AbortController();
    // Ctrl-C lands while the one ask is on its way, so the command does not start over.
    f.requestBackend.mockImplementation(async (profile, r) => {
      if (r.operation !== "agent_runtime.transition") return held(profile, r);
      stop.abort();
      throw new BackendTransportError("backend_transport_remote_error", { details: {
        code: "agent_runtime_source_retained", disposition: "terminal", reasonCode: "agent_working" } });
    });
    const report = await collectRunsCommand({ ...f, errorOutput: () => {}, environment: {}, signal: stop.signal,
      opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(report.accountSwitch).toMatchObject({ state: "refused", error: { remoteCode: "agent_runtime_source_retained" } });
    expect(report.accountSwitch).not.toHaveProperty("asksOnce");
    expect(f.requestBackend.mock.calls.filter(([, r]) => r.operation === "agent_runtime.transition")).toHaveLength(1);
    const text = formatRunsCommand(report);
    expect(text).not.toContain("cancel that one first");
    expect(text).toContain("Retry once the session is idle");
    expect(text).not.toContain("--when-idle");
  });

  it("tells a Terminal switch to an account no agent has run on to read the new session before sending", async () => {
    const notice = (f) => "The new session may open on a one-time provider notice; " +
      `check it with dure read ${f.entry.name} before sending.`;
    const fresh = accountFixture("claude", "local", "native_cli", { agentRan: false });
    const preview = await collectRunsCommand(fresh);
    expect(preview.accountSwitch).toMatchObject({ state: "preview", accountAgentRan: false });
    expect(formatRunsCommand(preview)).toContain(notice(fresh));
    const applied = await collectRunsCommand({ ...fresh, opts: { ...fresh.opts, confirmRestart: true } });
    expect(applied.accountSwitch).toMatchObject({ state: "completed", accountAgentRan: false });
    expect(formatRunsCommand(applied).split("\n").filter((line) => line === notice(fresh))).toHaveLength(1);

    const used = accountFixture("claude", "local", "native_cli", { agentRan: true });
    const switched = await collectRunsCommand({ ...used, opts: { ...used.opts, confirmRestart: true } });
    expect(switched.accountSwitch).toMatchObject({ state: "completed", accountAgentRan: true });
    expect(formatRunsCommand(switched)).not.toContain("one-time provider notice");

    // A Chat session draws no provider dialog, and an older backend says
    // nothing either way.
    for (const f of [accountFixture("claude", "local", "structured_protocol", { agentRan: false }),
      accountFixture()]) {
      const report = await collectRunsCommand(f);
      expect(report.accountSwitch).not.toHaveProperty("accountAgentRan");
      expect(formatRunsCommand(report)).not.toContain("one-time provider notice");
    }
  });

  it("says that recovery keeps an agent on an account the recovery list leaves out (#3155)", async () => {
    const policy = (accounts, enabled = true) => ({ schemaVersion: 1, providerId: "claude", revision: 2, enabled,
      accounts, activatedAtMs: 1, updatedAtMs: 1 });
    const other = { profile: { schemaVersion: 1, providerId: "claude", referenceId: "other",
      credentialGeneration: "generation-9" }, name: "Other" };
    const kept = (f) => "Account work is not on the recovery list: automatic recovery keeps an agent there at its " +
      `limit unless recovery was turned on for it with dure runs recovery ${f.entry.name} on.`;
    const unlisted = accountFixture("claude", "local", "native_cli", { policy: policy([other]) });
    const preview = await collectRunsCommand(unlisted);
    expect(preview.accountSwitch).toMatchObject({ state: "preview", recoveryListed: false });
    expect(formatRunsCommand(preview)).toContain(kept(unlisted));
    const applied = await collectRunsCommand({ ...unlisted, opts: { ...unlisted.opts, confirmRestart: true } });
    expect(applied.accountSwitch).toMatchObject({ state: "completed", recoveryListed: false });
    expect(formatRunsCommand(applied).split("\n").filter((line) => line === kept(unlisted))).toHaveLength(1);

    const listed = accountFixture("claude", "local", "native_cli", { policy: policy([other, {
      profile: { schemaVersion: 1, providerId: "claude", referenceId: "work", credentialGeneration: "generation-2" },
      name: "Work" }]) });
    const switched = await collectRunsCommand({ ...listed, opts: { ...listed.opts, confirmRestart: true } });
    expect(switched.accountSwitch).toMatchObject({ state: "completed", recoveryListed: true });
    expect(formatRunsCommand(switched)).not.toContain("not on the recovery list");

    // With switching off, or no policy, the list decides nothing.
    for (const f of [accountFixture("claude", "local", "native_cli", { policy: policy([other], false) }),
      accountFixture()]) {
      const report = await collectRunsCommand(f);
      expect(report.accountSwitch).not.toHaveProperty("recoveryListed");
      expect(formatRunsCommand(report)).not.toContain("not on the recovery list");
    }
  });

  it("switches a running Agent whose conversation the backend never recorded, on the one its session names", async () => {
    const unrecorded = (health, conversation) => {
      const f = accountFixture();
      const source = f.runtime.receipt.authority.authority;
      Object.assign(source, { hostInstanceId: "host-1", terminalEpoch: "terminal-1" });
      f.runtime.receipt.providerConversationRef = null;
      const answer = f.requestBackend.getMockImplementation();
      f.requestBackend.mockImplementation(async (profile, request) => {
        const answered = await answer(profile, request);
        return request.operation === "agent_runtime.transition" ? { result: { schemaVersion: 1,
          receipt: { ...answered.result.receipt, providerConversationRef: "conversation-1" } } } : answered;
      });
      const run = async () => ({ kind: "success", stdout: JSON.stringify({ health, host_instance_id: "host-1", terminal_epoch: "terminal-1",
        ...(conversation ? { providerConversationIdentity: { conversation_id: conversation } } : {}) }) });
      return { ...f, command: "hmux", run };
    };
    const named = unrecorded("healthy", "conversation-1");
    expect(await collectRunsCommand(named)).toMatchObject({ ok: true, accountSwitch: { state: "preview", conversationId: "conversation-1" } });
    expect(await collectRunsCommand({ ...named, opts: { ...named.opts, confirmRestart: true } }))
      .toMatchObject({ ok: true, accountSwitch: { state: "completed", conversationId: "conversation-1" } });
    // A session that names none, or that ended, has nothing to keep.
    for (const f of [unrecorded("healthy"), unrecorded("exited", "conversation-1")]) {
      expect(await collectRunsCommand(f)).toMatchObject({ ok: false, error: { code: "account_switch_source_unavailable" } });
    }
  });

  it.each(["claude", "codex"])("previews %s account selection with an exact replay command and no mutations", async (provider) => {
    const f = accountFixture(provider);
    const report = await collectRunsCommand(f);
    expect(report).toMatchObject({ ok: true, accountSwitch: { state: "preview", account: "work",
      providerId: provider, conversationId: "conversation-1", execution: "not_requested", source: "running" } });
    const c = report.accountSwitch.continuation;
    expect(c.start).toEqual(["runtime", "switch", f.entry.agentId, "terminal", "--account", "work",
      "--credential-generation", "generation-2", "--expected-revision", "1", "--idempotency-key", c.requestId,
      "--backend", "local", "--json"]);
    expect(c.retry).toEqual(c.start);
    expect(c.status).toEqual(["runtime", "get", f.entry.agentId, "--backend", "local", "--json"]);
    expect(operations(f)).toEqual(switchReads());
    const text = formatRunsCommand(report);
    expect(text).toContain("Apply:");
    // The restart takes the session's background work with it; say so before Apply.
    expect(text).toContain("Apply restarts this Agent's provider process with this account and the same conversation.");
    expect(text).toContain("The new process does not take over background work the session started (shells, subagents or workflows)");
    expect(text).toContain("Cron jobs and wakeups it scheduled do not hold the switch, and the resumed session is told to check them.");
    expect(text).not.toContain("This Agent is stopped.");
  });

  it("does not say that schedules let a Chat session switch", async () => {
    const f = accountFixture("claude", "local", "structured_protocol");
    const text = formatRunsCommand(await collectRunsCommand(f));
    expect(text).toContain("Apply:");
    expect(text).not.toContain("do not hold the switch");
  });

  it("names the lost background work only in the preview of a running Agent", async () => {
    const f = accountFixture();
    const applied = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(applied.accountSwitch).toMatchObject({ state: "completed", source: "running" });
    expect(formatRunsCommand(applied)).not.toContain("Background work the session started");
    const unconfirmed = await collectRunAccountSwitch({ run: f.entry, account: "work", backend: f.backend,
      requestBackend: f.requestBackend, observation: { schemaVersion: 1, state: "transitioning", agentId: f.entry.agentId } });
    expect(unconfirmed).toMatchObject({ ok: false, error: { code: "account_switch_source_unavailable" } });
    expect(unconfirmed).not.toHaveProperty("source");
    expect(formatRunAccountSwitch(unconfirmed, { agentId: f.entry.agentId, name: "worker", selector: "worker" })).not.toContain("Background work the session started");
  });

  it.each([...["claude", "codex"].flatMap((provider) => ["local", "ssh"].flatMap((kind) =>
    ["native_cli", "structured_protocol"].map((mode) => [provider, kind, mode]))),
  ["antigravity", "local", "native_cli"], ["antigravity", "ssh", "native_cli"]])(
    "switches %s over %s preserving %s through the existing backend transition", async (provider, kind, mode) => {
      const f = accountFixture(provider, kind, mode);
      const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
      expect(report).toMatchObject({ ok: true, accountSwitch: { state: "completed", execution: "completed" } });
      const transition = f.requestBackend.mock.calls.at(-1)[1];
      expect(transition).toEqual({ requestId: report.accountSwitch.continuation.requestId,
        operation: "agent_runtime.transition", requiredCapabilities: ["agent_runtime.transition"],
        body: { schemaVersion: 1, agentId: f.entry.agentId, targetInteractionProfile: mode,
          expectedSourceRevision: 1, targetExecutionProfile: { kind: "credential_reference",
            reference_id: "work", credential_generation: "generation-2" } } });
      expect(operations(f)).toEqual([...switchReads(mode), "agent_runtime.transition"]);
    },
  );

  describe("an Antigravity switch that makes an account share its conversations (#2046)", () => {
    const kept = (name) => `~/.dure/accounts/antigravity-${name}/.gemini/antigravity-cli/before-sharing`;
    const EXPLAINED = "To keep the conversation, this switch makes an account share its conversations: from then on they " +
      "are listed together with those of your other Antigravity accounts, also in Antigravity outside Dure.";
    /** `own` are the accounts that still keep their own conversations. */
    function sharingFixture({ own = ["work"], source = "default", account = "work", staysBehind } = {}) {
      const f = accountFixture("antigravity");
      const profiles = ["home", "work"].map((referenceId) => ({ schemaVersion: 1, providerId: "antigravity", referenceId,
        credentialGeneration: `generation-${referenceId}` }));
      f.runtime.receipt.executionProfile = source === "default" ? { kind: "provider_default" }
        : { kind: "credential_reference", reference_id: source, credential_generation: `generation-${source}` };
      const answer = f.requestBackend.getMockImplementation();
      f.requestBackend.mockImplementation(async (profile, request) => request.operation === "provider_recovery.get"
        ? { result: { schemaVersion: 1, profiles, policy: null, ...(own && { ownConversations:
          profiles.filter(({ referenceId }) => own.includes(referenceId))
            .map((one) => ({ ...one, keptFolder: kept(one.referenceId), ...(staysBehind === undefined ? {} : { staysBehind }) })) }) } }
        : answer(profile, request));
      // Not the environment of whoever runs the tests, which may be an agent's.
      const run = (opts, scope) => collectRunsCommand({ ...f, environment: {}, opts: { ...f.opts, account, ...opts }, ...scope });
      const sent = () => f.requestBackend.mock.calls.map(([, request]) => request)
        .filter(({ operation }) => operation === "agent_runtime.transition").map(({ body }) => body);
      return { ...f, run, sent };
    }

    it("says what changes and where the old folder stays, and asks for its own flag", async () => {
      const f = sharingFixture();
      const preview = await f.run({});
      expect(preview).toMatchObject({ ok: true, accountSwitch: { state: "preview",
        sharesConversations: [{ account: "work", accountLabel: "work", keptFolder: kept("work") }] } });
      expect(preview.accountSwitch.continuation.start).toContain("--share-conversations");
      const text = formatRunsCommand(preview);
      expect(text).toContain(EXPLAINED);
      expect(text).toContain("It changes: work.");
      expect(text).toContain("Sign-ins and project permissions stay with their accounts. The old folders stay as they were:");
      expect(text).toContain(`  work: ${kept("work")}`);
      expect(text).toMatch(/Apply: .* --confirm-restart --share-conversations/);
    });

    it.each([[1, "1 other file of account work stays only there, because the shared folder has a different one by that name."],
      [3, "3 other files of account work stay only there, because the shared folder has different ones by those names."]])(
      "says before and after that %d other files stay behind", async (staysBehind, line) => {
        const f = sharingFixture({ staysBehind });
        expect(formatRunsCommand(await f.run({}))).toContain(line);
        const done = formatRunsCommand(await f.run({ confirmRestart: true, shareConversations: true }));
        expect(done).toContain(line);
        expect(done).toContain(`  work: ${kept("work")}`);
      });

    it.each([0, -1, 1.5, "2", null])("mentions nothing that stays behind for %s", async (staysBehind) => {
      const f = sharingFixture({ staysBehind });
      expect(formatRunsCommand(await f.run({}))).not.toContain("stay only there");
      expect(formatRunsCommand(await f.run({ confirmRestart: true, shareConversations: true })))
        .not.toContain("The old folders");
    });

    it("never takes --confirm-restart as that agreement", async () => {
      const f = sharingFixture();
      const refused = await f.run({ confirmRestart: true });
      expect(refused).toMatchObject({ ok: false, accountSwitch: { state: "not_agreed", execution: "refused",
        error: { code: "account_switch_shares_conversations" } } });
      expect(f.sent()).toEqual([]);
      expect(runsCommandExitCode(refused)).toBe(2);
      const text = formatRunsCommand(refused);
      expect(text).toContain("Nothing was stopped or switched. --confirm-restart does not agree to this");
      expect(text).toContain(kept("work"));
      expect(text).toMatch(/Apply and agree: .* --confirm-restart --share-conversations/);
      const waited = await f.run({ confirmRestart: true, whenIdle: true });
      expect(waited.accountSwitch.state).toBe("not_agreed");
      expect(JSON.stringify(waited)).not.toContain("--when-idle");
    });

    it("sends the agreement with the switch", async () => {
      const f = sharingFixture();
      const applied = await f.run({ confirmRestart: true, shareConversations: true });
      expect(applied).toMatchObject({ ok: true, accountSwitch: { state: "completed" } });
      expect(f.sent()).toMatchObject([{ shareConversations: true }]);
    });

    it("names both accounts when both change, and the one left for the provider's own sign-in", async () => {
      const both = await sharingFixture({ own: ["home", "work"], source: "home" }).run({});
      expect(both.accountSwitch.sharesConversations.map(({ account }) => account)).toEqual(["home", "work"]);
      const leaving = await sharingFixture({ own: ["home"], source: "home", account: "default" }).run({});
      expect(leaving.accountSwitch.sharesConversations.map(({ account }) => account)).toEqual(["home"]);
    });

    it("offers no switch on a backend that keeps each conversation on its account", async () => {
      const f = sharingFixture({ own: null });
      for (const opts of [{}, { confirmRestart: true, shareConversations: true }]) {
        const report = await f.run(opts);
        expect(report).toMatchObject({ ok: false, accountSwitch: { error: { code: "account_switch_backend_outdated" } } });
        expect(formatRunsCommand(report)).not.toContain("Apply:");
      }
      expect(f.sent()).toEqual([]);
    });

    it.each([["shared accounts", []], ["an account outside the switch", ["home"]]])(
      "asks for nothing more with %s", async (_name, own) => {
        const f = sharingFixture({ own });
        expect((await f.run({})).accountSwitch).not.toHaveProperty("sharesConversations");
        expect(await f.run({ confirmRestart: true, shareConversations: true })).toMatchObject({ ok: true });
        // Never agreed to on the person's behalf where nothing was shown.
        expect(f.sent()[0]).not.toHaveProperty("shareConversations");
      });

    it("shows a refusal that came before anything stopped as one, not as an uncertain switch", async () => {
      const f = sharingFixture();
      const answer = f.requestBackend.getMockImplementation();
      f.requestBackend.mockImplementation(async (profile, request) => {
        if (request.operation !== "agent_runtime.transition") return answer(profile, request);
        throw new BackendTransportError("backend_transport_remote_error",
          { details: { code: "account_conversations_conflict", disposition: "terminal",
            remoteMessage: "conversation 1111 is already in the shared folder with other content, so nothing was changed" } });
      });
      const report = await f.run({ confirmRestart: true, shareConversations: true });
      expect(report).toMatchObject({ ok: false, accountSwitch: { state: "not_shared", execution: "refused" } });
      const text = formatRunsCommand(report);
      expect(text).toContain("account_conversations_conflict: conversation 1111 is already in the shared folder with other content");
      expect(text).toContain("Nothing was stopped or switched.");
      expect(text).not.toContain("The switch may have happened");
    });

    it("names every account a stopped Agent may have run on when its backend doesn't say which, and that one when it does", async () => {
      const f = sharingFixture({ own: ["home", "work"] });
      const closed = { schemaVersion: 1, state: "closed", agentId: f.entry.agentId, operationId: "close-operation",
        stage: "stopped", projectionContext: f.runtime.projectionContext,
        source: { selectionRevision: 4, interactionProfile: "native_cli",
          launchSelection: { model: null, effort: null, permissionMode: "default" } } };
      const preview = async (requestBackend, account) => {
        const report = await collectRunAccountSwitch({ run: f.entry, observation: closed, account,
          backend: f.backend, requestBackend });
        return [report, formatRunAccountSwitch(report, { agentId: f.entry.agentId, name: "worker", selector: "worker" })];
      };
      const [both, text] = await preview(f.requestBackend, "work");
      expect(both.sharesConversations).toMatchObject([{ account: "home", possible: true }, { account: "work" }]);
      expect(text).toContain(EXPLAINED);
      expect(text).toContain("It changes: work.");
      expect(text).toContain("It also changes the account this stopped Agent last ran on, if that is home.");
      // Where only the unknown account may change, the person still reads to what they agree.
      const [only, possible] = await preview(sharingFixture({ own: ["home"] }).requestBackend, "work");
      expect(only.sharesConversations).toMatchObject([{ account: "home", possible: true }]);
      expect(possible).toContain(EXPLAINED);
      expect(possible).toContain("It changes the account this stopped Agent last ran on, if that is home.");
      // A backend since #2733 names the account it ran on, and the switch says which.
      const ranOn = { kind: "credential_reference", reference_id: "home", credential_generation: "generation-1" };
      const named = await collectRunAccountSwitch({ run: f.entry, account: "work", backend: f.backend,
        requestBackend: f.requestBackend, observation: { ...closed, source: { ...closed.source, executionProfile: ranOn } } });
      expect(named.sharesConversations).toEqual([expect.objectContaining({ account: "home" }),
        expect.objectContaining({ account: "work" })]);
      expect(named.sharesConversations.some((one) => one.possible)).toBe(false);
      const namedText = formatRunAccountSwitch(named, { agentId: f.entry.agentId, name: "worker", selector: "worker" });
      expect(namedText).toContain("It changes: home, work.");
      expect(namedText).not.toContain("if that is");
    });

    it("says that the sharing failed, not the new account's provider, when it parks the switch", async () => {
      const f = sharingFixture();
      const answer = f.requestBackend.getMockImplementation();
      let parked = false;
      f.requestBackend.mockImplementation(async (profile, request) => {
        if (request.operation === "agent_runtime.transition") {
          parked = true;
          throw new BackendTransportError("backend_transport_remote_error",
            { details: { code: "agent_runtime_repair_required", disposition: "terminal" } });
        }
        if (parked && request.operation === "agent_runtime.projection.inspect") {
          return { result: { schemaVersion: 1, state: "transitioning", stage: "repair_required", agentId: f.entry.agentId,
            projectionContext: f.runtime.projectionContext, operationId: "switch-operation", journalRevision: 2,
            targetInteractionProfile: "native_cli", targetExecutionProfile: { kind: "provider_default" },
            targetFailure: { kind: "runtime_unavailable", providerCode: "account_conversation_still_open" } } };
        }
        return answer(profile, request);
      });
      const report = await f.run({ confirmRestart: true, shareConversations: true });
      expect(report).toMatchObject({ ok: false, accountSwitch: { state: "exited" } });
      expect(formatRunsCommand(report)).toContain("The old session stopped, but the accounts could not share the " +
        "conversation (runtime_unavailable (account_conversation_still_open)), so nothing is running now.");
    });

    it.each([["without --confirm-restart", ["switch-account", "worker", "--account", "work", "--share-conversations"]],
      ["for another action", ["list", "--share-conversations"]],
      ["for a new Agent", ["resume", "--conversation", "conversation-1", "--provider", "antigravity", "--new-agent",
        "--account", "work", "--confirm-restart", "--share-conversations"]]])(
      "refuses the flag %s", async (_name, args) => {
        const f = sharingFixture();
        const report = await collectRunsCommand({ ...f, opts: parseRunsOptions(args) });
        expect(report).toMatchObject({ ok: false, error: { code: "runs_request_invalid" } });
      });

    it.each([["switch-account", {}],
      ["resume --conversation", { rest: ["resume"], conversation: "conversation-1", provider: "antigravity" }]])(
      "never takes the agreement from an agent in %s, before anything else is asked", async (_name, opts) => {
        const f = sharingFixture();
        const resolveBackend = vi.fn();
        const agree = { confirmRestart: true, shareConversations: true, ...opts };
        const refused = await f.run(agree, { resolveBackend, environment: { DURE_AGENT_ID: "agent-hurried" } });
        expect(refused).toMatchObject({ ok: false, error: { code: "person_agreement_required" } });
        expect(refused.error.message).toContain("--share-conversations is for the person to give");
        expect(refused.error.message).toContain("switch this agent in the Dure app, from its account menu, " +
          "or to run the same command in their own terminal");
        expect(resolveBackend).not.toHaveBeenCalled();
        expect(f.requestBackend).not.toHaveBeenCalled();
        expect(runsCommandExitCode(refused)).toBe(2);
      });

    it("still shows an agent the preview, which agrees to nothing", async () => {
      const f = sharingFixture();
      expect(await f.run({}, { environment: { DURE_AGENT_ID: "agent-hurried" } }))
        .toMatchObject({ ok: true, accountSwitch: { state: "preview" } });
    });
  });

  it("names resume, not a replay of the refused switch, when the new account's provider does not start", async () => {
    const f = accountFixture("claude", "local", "structured_protocol");
    const answer = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, request) => {
      if (request.operation === "agent_runtime.transition") {
        throw new BackendTransportError("backend_transport_remote_error",
          { details: { code: "agent_runtime_repair_required", disposition: "terminal" } });
      }
      return answer(profile, request);
    });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "exited", execution: "failed",
      error: { remoteCode: "agent_runtime_repair_required" } } });
    expect(report.accountSwitch.continuation.resume).toEqual(["runs", "resume", f.entry.agentId, "--confirm-restart",
      "--backend", "local", "--json"]);
    expect(runsCommandExitCode(report)).toBe(2);
    const text = formatRunsCommand(report);
    expect(text).toContain("The provider didn't start on the new account, so nothing is running now.");
    expect(text).toContain(`Resume: dure runs resume ${f.entry.name} --confirm-restart`);
    expect(text).not.toContain("Retry:");
    expect(text).not.toContain("After an uncertain response");
  });

  it("says the switch waits for the old session, and needs no retry, when Hmux cannot confirm that it stopped", async () => {
    const f = accountFixture();
    const answer = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, request) => {
      if (request.operation === "agent_runtime.transition") {
        throw new BackendTransportError("backend_transport_remote_error",
          { details: { code: "agent_runtime_stop_outcome_unknown", disposition: "retry_same" } });
      }
      return answer(profile, request);
    });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "waiting", execution: "admitted",
      error: { remoteCode: "agent_runtime_stop_outcome_unknown" } } });
    expect(runsCommandExitCode(report)).toBe(MANAGED_REHOST_RUNNING_EXIT_CODE);
    const text = formatRunsCommand(report);
    expect(text).toContain("Hmux could not confirm that the old session stopped, so the switch waits for it. " +
      "Dure keeps trying on its own and finishes the switch once that session has stopped.");
    expect(text).toContain(`Status: dure runtime get ${f.entry.agentId} --backend local --json`);
    expect(text).toContain("Running the switch again is not needed.");
    expect(text).not.toContain("Retry:");
  });

  it.each([
    ["admitted", undefined, "A runtime change (operation operation-1) is waiting to stop this Agent's old session. " +
      "Dure goes on with it by itself; dure runtime get AGENT shows when it is done."],
    ["source_stopped", undefined, "A runtime change (operation operation-1) is starting this Agent's new session."],
    ["target_started", undefined, "A runtime change (operation operation-1) is recording this Agent's new session."],
    // A woken Agent is starting again: it runs once that ends.
    ["source_stopped", { state: "requested" },
      "This Agent is restarting (operation operation-1) and goes on by itself. Try again in a few seconds"],
    // Update agents' one request stops it and starts it again.
    ["admitted", { state: "wake_after_stop" },
      "This Agent is restarting (operation operation-1) and goes on by itself. Try again in a few seconds"],
    // A hibernated Agent waits for a wake, not for a change to finish.
    ["source_stopped", { state: "waiting" },
      "A runtime transition is in progress (operation operation-1, stage source_stopped)."],
  ])("names what a switch refused during a %s change waits for", async (stage, deferredTarget, reason) => {
    const f = accountFixture();
    const observation = { schemaVersion: 1, state: "transitioning", agentId: f.entry.agentId,
      operationId: "operation-1", stage, ...(deferredTarget ? { deferredTarget } : {}) };
    const refused = await collectRunAccountSwitch({ run: f.entry, account: "work", backend: f.backend,
      requestBackend: f.requestBackend, observation });
    expect(refused).toMatchObject({ ok: false, error: { code: "account_switch_source_unavailable" } });
    expect(refused.error.message).toContain(reason.replace("AGENT", f.entry.agentId));
  });

  it.each([
    ["names why the new account's provider did not start, from the change the switch parked",
      { kind: "launch_failed", providerCode: "initial_prompt_launch_unsupported" },
      " (launch_failed (initial_prompt_launch_unsupported)), so nothing is running now. Resume restarts"],
    // The check its login failed, which a backend since #3845 names (#2662).
    ["says what to fix when the new login failed a check of the account's folder",
      { kind: "credential_unavailable", providerCode: "provider_credential_profile_unavailable",
        check: "provider_account_login_exposed" },
      ", so nothing is running now. " +
      "The login of work can't be used on this backend: other users of this computer can read its sign-in, " +
      "so sign the account in again. Resume restarts"],
    // The same when the backend's answer ran out of time and the runtime, read after it,
    // shows the switch parked.
    ["says what to fix when the switch's answer was lost and it parked",
      { kind: "credential_unavailable", providerCode: "provider_credential_profile_unavailable",
        check: "provider_account_login_exposed" },
      ", so nothing is running now. " +
      "The login of work can't be used on this backend: other users of this computer can read its sign-in, " +
      "so sign the account in again. Resume restarts",
      new BackendTransportError("backend_transport_remote_error",
        { details: { code: "backend_request_deadline_exceeded" } })],
    ["reads as before for a check this client doesn't know",
      { kind: "credential_unavailable", providerCode: "provider_credential_profile_unavailable",
        check: "credential_overlay_new_check" },
      " (credential_unavailable (provider_credential_profile_unavailable)), so nothing is running now. Resume restarts"],
  ])("%s", async (_, targetFailure, words, lost) => {
    const f = accountFixture("claude", "local", "native_cli");
    const answer = f.requestBackend.getMockImplementation();
    let parked = false;
    f.requestBackend.mockImplementation(async (profile, request) => {
      if (request.operation === "agent_runtime.transition") {
        parked = true;
        throw lost ?? new BackendTransportError("backend_transport_remote_error",
          { details: { code: "agent_runtime_repair_required", disposition: "terminal" } });
      }
      if (parked && request.operation === "agent_runtime.projection.inspect") {
        return { result: { schemaVersion: 1, state: "transitioning", agentId: f.entry.agentId,
          projectionContext: f.runtime.projectionContext, operationId: "switch-operation", stage: "repair_required",
          journalRevision: 2, targetInteractionProfile: "native_cli",
          targetExecutionProfile: { kind: "credential_reference", reference_id: "work", credential_generation: "generation-2" },
          targetFailure } };
      }
      return answer(profile, request);
    });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "exited", execution: "failed" } });
    expect(formatRunsCommand(report)).toContain(`The provider didn't start on the new account${words}`);
    // The codes stay in --json.
    expect(report.accountSwitch.error.targetFailure).toBe(`${targetFailure.kind} (${targetFailure.providerCode})`);
  });

  it.each([
    ["a registered account", "work", { kind: "credential_reference", reference_id: "work", credential_generation: "generation-2" }],
    ["the provider default", "default", { kind: "provider_default" }],
  ])("says a switch to %s the Agent already uses changes nothing, and names resume", async (_label, account, profile) => {
    for (const mode of ["native_cli", "structured_protocol"]) {
      const f = accountFixture("claude", "local", mode);
      f.runtime.receipt.executionProfile = profile;
      const transitions = () => f.requestBackend.mock.calls.filter((c) => c[1].operation === "agent_runtime.transition");
      for (const confirmRestart of [false, true]) {
        const report = await collectRunsCommand({ ...f, opts: { ...f.opts, account, confirmRestart } });
        expect(report).toMatchObject({ ok: true, accountSwitch: { state: "unchanged", execution: "not_needed",
          continuation: { resume: ["runs", "resume", f.entry.agentId, "--confirm-restart", "--backend", "local", "--json"] } } });
        expect(report.accountSwitch.continuation).not.toHaveProperty("start");
        expect(runsCommandExitCode(report)).toBe(0);
        const text = formatRunsCommand(report);
        expect(text).toContain("This Agent already uses this account, so nothing was switched or restarted.");
        expect(text).toContain(`If its provider has stopped: dure runs resume ${f.entry.name} --confirm-restart`);
        expect(text).not.toContain("Apply");
        expect(text).not.toContain("(completed)");
        // The preview asks nothing; an apply reports the backend's own answer.
        expect(transitions()).toHaveLength(confirmRestart ? 1 : 0);
      }
    }
  });

  it("switches explicitly to provider default without looking up another personal account", async () => {
    const f = accountFixture();
    f.runtime.receipt.executionProfile = { kind: "credential_reference", reference_id: "work",
      credential_generation: "generation-2" };
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, account: "default", confirmRestart: true } });
    expect(report.ok).toBe(true);
    expect(operations(f)).toEqual([...switchReads().filter((operation) => operation !== "provider_recovery.get"),
      "agent_runtime.transition"]);
    expect(f.requestBackend.mock.calls.at(-1)[1].body.targetExecutionProfile).toEqual({ kind: "provider_default" });
  });

  /**
   * The backend commits a Terminal target even when its provider exited as it
   * started, so recovery can resume it. Hmux then shows that exact generation
   * as an exited tombstone, and headless nothing else restarts it.
   */
  function switchedTargetFixture({ health = "exited", kind = "local", generation = "same", restarted = "healthy" } = {}) {
    const f = accountFixture("claude", kind);
    const source = f.runtime.receipt.authority.authority;
    const target = { ...source, sessionId: "session-after-switch", hostInstanceId: "host-after-switch",
      terminalEpoch: "terminal-after-switch", binding: { ...source.binding, sessionId: "session-after-switch",
        providerConversationId: "conversation-1" } };
    const switched = { ...f.runtime.receipt, selectionRevision: 2,
      executionProfile: { kind: "credential_reference", reference_id: "work", credential_generation: "generation-2" },
      authority: { interactionProfile: "native_cli", authority: target } };
    const sessions = [];
    const started = [];
    const run = vi.fn(async (argv) => {
      const value = (flag) => argv[argv.indexOf(flag) + 1];
      if (argv[2] === "session" && argv[3] === "show") {
        sessions.push([argv[4], value("--workspace")]);
        return { kind: "success", stdout: JSON.stringify(argv[4] === "session-restarted"
          ? { health: restarted, host_instance_id: "host-restarted", terminal_epoch: "terminal-restarted" }
          : { health, host_instance_id: generation === "same" ? "host-after-switch" : "host-later",
            terminal_epoch: "terminal-after-switch" }) };
      }
      if (argv[1] === "managed-rehost-resolve") {
        return { kind: "success", stdout: JSON.stringify({ schema: "hmux-managed-rehost-resolution-v1",
          schemaVersion: 1, state: "not_found", source: { sessionId: value("--session"), workspaceId: value("--workspace") } }) };
      }
      if (argv[1] === "managed-rehost-start") {
        started.push(argv);
        return { kind: "success", stdout: JSON.stringify({ schema: "hmux-managed-rehost-v1", schemaVersion: 1,
          operationId: value("--operation-id"), replayed: false,
          sourceStopReceipt: { sessionId: value("--session"), workspaceId: value("--workspace") },
          replacementReceipt: { sessionId: "session-restarted", workspaceId: value("--workspace") } }) };
      }
      throw new Error(`Unexpected native command: ${argv.join(" ")}`);
    });
    let committed = false;
    const restartedTarget = { ...target, sessionId: "session-restarted", hostInstanceId: "host-restarted",
      terminalEpoch: "terminal-restarted", binding: { ...target.binding, sessionId: "session-restarted" } };
    const published = { schemaVersion: 1, receipt: { ...switched, selectionRevision: 3,
      authority: { interactionProfile: "native_cli", authority: restartedTarget } } };
    f.requestBackend.mockImplementation(async (_backend, request) => {
      if (request.operation === "agent_spawn.list") return { result: f.page };
      if (request.operation === "agent_runtime.projection.inspect") {
        return { result: committed ? { ...f.runtime, receipt: switched } : f.runtime };
      }
      if (request.operation === "provider_recovery.get") return { result: { schemaVersion: 1, profiles: [f.profile], policy: null } };
      if (request.operation === "agent_runtime.transition") {
        committed = true;
        return { result: { schemaVersion: 1, receipt: switched } };
      }
      if (request.operation === "agent_runtime.native_rehost.reconcile") return { result: published };
      throw new Error(`Unexpected operation ${request.operation}`);
    });
    const apply = () => collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true },
      command: "hmux", run, settle: fakeClock() });
    return { ...f, run, sessions, started, apply };
  }

  it("restarts the same conversation when the switched provider exited as it started", async () => {
    const f = switchedTargetFixture();
    const report = await f.apply();
    expect(report).toMatchObject({ ok: true, accountSwitch: { state: "completed", execution: "completed",
      targetExited: true, conversationId: "conversation-1",
      restart: { ok: true, state: "completed", nativeExecution: "completed", publication: "published" } } });
    const workspace = f.runtime.receipt.authority.authority.runtimeWorkspaceId;
    expect(f.sessions[0]).toEqual(["session-after-switch", workspace]);
    expect(f.sessions.at(-1)).toEqual(["session-restarted", workspace]);
    expect(f.started).toHaveLength(1);
    expect(f.started[0][f.started[0].indexOf("--session") + 1]).toBe("session-after-switch");
    expect(runsCommandExitCode(report)).toBe(0);
    expect(formatRunsCommand(report)).toContain("exited as it started on the new account; restarted the same conversation");
    expect(formatRunsCommand(report)).not.toContain("was not told");
    // That restart takes no first prompt, so the person is told instead.
    const { accountSwitch } = report;
    const scheduled = { ...accountSwitch, result: { ...accountSwitch.result,
      receipt: { ...accountSwitch.result.receipt, scheduledBeforeRestart: [] } } };
    for (const state of ["completed", "exited"]) {
      expect(formatRunsCommand({ ...report, accountSwitch: { ...scheduled, state } })).toContain("the new session was not told");
    }
  });

  it("reports a switched provider that exited and could not be restarted instead of success", async () => {
    const f = switchedTargetFixture();
    const native = f.run.getMockImplementation();
    f.run.mockImplementation(async (argv) => argv[1] === "managed-rehost-start"
      ? { kind: "nonzero", stderr: "hmux: error: hmux_managed_rehost_unavailable: refused" } : native(argv));
    const report = await f.apply();
    expect(report.ok).toBe(false);
    expect(report.accountSwitch).toMatchObject({ ok: false, state: "exited", execution: "completed", targetExited: true });
    expect(runsCommandExitCode(report)).not.toBe(0);
    const text = formatRunsCommand(report);
    expect(text).toContain("exited as it started on the new account, and nothing is running now");
    expect(text).toContain(`Resume: dure runs resume ${f.entry.name} --confirm-restart`);
    expect(text).not.toContain("Retry: dure runtime switch");
  });

  it("directs desktop users to the Agents page to register an account", () => {
    expect(RUNS_HELP).toContain("Settings → Agents. Busy work is retained");
  });

  it("does not call a restart running when the provider exits again on the new account", async () => {
    const f = switchedTargetFixture({ restarted: "exited" });
    const report = await f.apply();
    expect(report.ok).toBe(false);
    expect(report.accountSwitch).toMatchObject({ state: "exited", targetExited: true,
      error: { code: "account_switch_target_exited" }, restart: { ok: true, state: "completed" } });
    expect(f.started).toHaveLength(1);
    const text = formatRunsCommand(report);
    expect(text).toContain("exited again as it started on the new account");
    expect(text).toContain("sign-in under Settings → Agents, then resume.");
    expect(text).toContain(`Resume: dure runs resume ${f.entry.name} --confirm-restart`);
  });

  it.each([
    ["a running target", { health: "healthy" }],
    ["a later generation", { generation: "later" }],
  ])("leaves %s alone after the switch", async (_label, options) => {
    const f = switchedTargetFixture(options);
    const report = await f.apply();
    expect(report).toMatchObject({ ok: true, accountSwitch: { state: "completed" } });
    expect(report.accountSwitch.targetExited).toBeUndefined();
    expect(f.started).toEqual([]);
  });

  it("does not inspect a native session on an SSH backend's host from here", async () => {
    const f = switchedTargetFixture({ kind: "ssh" });
    const report = await f.apply();
    expect(report).toMatchObject({ ok: true, accountSwitch: { state: "completed" } });
    expect(f.run).not.toHaveBeenCalled();
  });

  it("names the usable registered accounts when the requested one is missing", async () => {
    const f = accountFixture("codex");
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, account: "display-name" } });
    expect(report.accountSwitch.error).toMatchObject({ code: "account_switch_account_unavailable" });
    expect(report.accountSwitch.error.message).toContain("Usable accounts: work.");
    expect(report.accountSwitch.error.message).toContain("dure recovery get codex --backend local");
  });

  it.each(["missing", "wrong_provider", "malformed", "duplicate"])("refuses %s account evidence before stopping anything", async (problem) => {
    const f = accountFixture();
    if (problem === "wrong_provider") f.profile.providerId = "codex";
    if (problem === "malformed") f.profile.credentialGeneration = "";
    if (problem === "missing") f.profile.referenceId = "another";
    if (problem === "duplicate") {
      const request = f.requestBackend.getMockImplementation();
      f.requestBackend.mockImplementation(async (backend, r) => r.operation === "provider_recovery.get"
        ? { result: { schemaVersion: 1, profiles: [f.profile, f.profile] } } : request(backend, r));
    }
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report.ok).toBe(false);
    expect(f.requestBackend).toHaveBeenCalledTimes(3);
  });

  it.each(["busy", "lost_response", "wrong_account", "wrong_conversation"])("retains exact retry instructions after %s without retrying", async (outcome) => {
    const f = accountFixture();
    const request = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation !== "agent_runtime.transition") return request(backend, r);
      if (outcome === "busy" || outcome === "lost_response") throw new Error(outcome);
      const response = await request(backend, r);
      if (outcome === "wrong_account") response.result.receipt.executionProfile = { kind: "provider_default" };
      else response.result.receipt.providerConversationRef = "another";
      return response;
    });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report.ok).toBe(false);
    expect(report.accountSwitch.continuation.retry).toEqual(report.accountSwitch.continuation.start);
    expect(formatRunsCommand(report)).toContain("Retry:");
    expect(operations(f)).toEqual([...switchReads(), "agent_runtime.transition"]);
  });

  it("lists the background work a busy refusal protects, in text and JSON", async () => {
    const f = accountFixture("claude");
    const request = f.requestBackend.getMockImplementation();
    const backgroundWork = {
      items: [
        { id: "shell-1", kind: "shell", label: "Run the release checks", startedUnixMs: 5 },
        { id: "a7f3", kind: "subagent", label: null, startedUnixMs: 6 },
      ],
      counts: { subagents: 1, workflows: 0, shells: 3, monitors: 0 }, truncated: true,
    };
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation !== "agent_runtime.transition") return request(backend, r);
      throw new BackendTransportError("backend_transport_remote_error", { details: {
        code: "agent_runtime_source_busy", disposition: "retry_same", reasonCode: "agent_background_work",
        backgroundWork } });
    });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report.accountSwitch).toMatchObject({ state: "refused", execution: "refused",
      error: { remoteCode: "agent_runtime_source_busy", reasonCode: "agent_background_work", backgroundWork } });
    const text = formatRunsCommand(report);
    expect(text).toContain("Nothing was stopped or switched.");
    expect(text).toContain("Still running in the session (1 subagent, 3 shells):\n" +
      "  shell shell-1: Run the release checks\n  subagent a7f3\n  …and 2 more");
    expect(text).toContain(`Retry once the session is idle: dure runs switch-account ${f.entry.name} --account work --confirm-restart`);
  });

  /** A switch the backend refused with `code`, and `message` when given,
   * then read once: as the runtime was before it, or as `after(f)` shows it
   * then. */
  it("says once that a switch refused for Antigravity first setup changed nothing", async () => {
    const message = "Nothing changed. Antigravity's first setup is still open for Work. Start an agent on it without a task and answer its questions in its terminal. Then try again.";
    const { report, text } = await switchRefused("antigravity_first_setup_open", undefined, message,
      { accountName: "Work", unchanged: true, disposition: "terminal" });
    expect(report.accountSwitch.error.message).toBe(message);
    expect(text).toContain(message);
    expect(text).not.toContain("Nothing was stopped or switched.");
  });

  async function switchRefused(code, after, message, details = {}) {
    const f = accountFixture("claude");
    const request = f.requestBackend.getMockImplementation();
    const operations = [];
    f.requestBackend.mockImplementation(async (backend, r) => {
      operations.push(r.operation);
      if (r.operation === "agent_runtime.transition") {
        // As the transport keeps a backend's refusal.
        throw new BackendTransportError("backend_transport_remote_error", { details: message
          ? remoteRefusalDetails(undefined, { code, message, details: { disposition: "retry_same", ...details } })
          : { code, disposition: "retry_same" } });
      }
      if (r.operation === "agent_runtime.projection.inspect" && after && operations.includes("agent_runtime.transition")) {
        return { result: after(f) };
      }
      return request(backend, r);
    });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    const sent = operations.slice(operations.indexOf("agent_runtime.transition"));
    // The switch is sent once and read once after its answer.
    expect(sent).toEqual(["agent_runtime.transition", "agent_runtime.projection.inspect"]);
    return { f, report, text: formatRunsCommand(report) };
  }
  const work = { kind: "credential_reference", reference_id: "work", credential_generation: "generation-2" };
  /** This switch to `work`, admitted and at `stage`. */
  const switchAt = (stage) => (f) => ({ schemaVersion: 1, state: "transitioning", agentId: f.entry.agentId,
    projectionContext: f.runtime.projectionContext, operationId: "runtime-transition-1", stage,
    journalRevision: 1, targetInteractionProfile: "native_cli", targetExecutionProfile: work });
  /** The next selection, on `executionProfile` in `mode`. */
  const selected = (executionProfile, mode = "native_cli") => (f) => ({ ...f.runtime, receipt: { ...f.runtime.receipt,
    selectionRevision: f.runtime.receipt.selectionRevision + 1, executionProfile,
    authority: { ...f.runtime.receipt.authority, interactionProfile: mode } } });

  it.each([
    ["can't be used", "provider_credential_profile_unavailable", "can't be used on this backend"],
    // Naming the account again reads its new login.
    ["was registered again", "provider_credential_profile_stale_generation", "was registered again after this command read it"],
  ])("refuses a switch whose login %s when the runtime is as it was (#2662, #2877)", async (_, code, words) => {
    // A backend refuses the target's login before it admits the switch.
    const { f, report, text } = await switchRefused(code);
    expect(report.accountSwitch).toMatchObject({ state: "refused", execution: "refused", error: { remoteCode: code } });
    expect(text).toContain(`${code}: The login of work ${words}, so nothing was stopped or switched.`);
    expect(text).toContain(`Try again: dure runs switch-account ${f.entry.name} --account work --confirm-restart`);
    expect(text).not.toContain("may have happened");
    expect(text).not.toContain("Retry once the session is idle");
  });

  it.each([
    ["the runtime is as it was", undefined],
    // Only a refusal before admission names them, so this switch changed
    // nothing, whatever else changed the Agent meanwhile.
    ["another change since", (f) => selected(f.runtime.receipt.executionProfile)(f)],
  ])("names the entries of the new account's folder and offers safe recovery when a switch is refused for them and %s (#2733, #3530)", async (_, after) => {
    const code = "provider_credential_profile_unavailable";
    // Older backend path: no reasonCheck or alternative in details, only the folder sentence.
    const { f, report, text } = await switchRefused(code, after, "credential_overlay_wrong_type: the account " +
      "folder has its own skills where Dure links the shared ones from the provider's home; move them out of the " +
      "folder and try again");
    expect(report.accountSwitch).toMatchObject({ state: "refused", execution: "refused", error: { remoteCode: code } });
    expect(report.accountSwitch.alternative).toBeUndefined();
    expect(text).toContain(`${code}: The login of work can't be used on this backend. The account folder has its ` +
      "own skills where Dure links the shared ones from the provider's home; leave them intact; use another account " +
      "or add a new one. Nothing was stopped or switched.");
    expect(text).toContain(`Sign in separately: dure accounts add ${f.entry.providerId} --name <new-name>`);
    expect(text).not.toContain("Switch to ");
    expect(text).not.toContain("move them out of");
    expect(text).not.toContain("may have happened");
  });

  it("offers the backend's suggested alternative account beside separate sign-in on an occupied-folder refusal (#3530)", async () => {
    const code = "provider_credential_profile_unavailable";
    const { f, report, text } = await switchRefused(code, undefined, "credential_overlay_wrong_type: the account " +
      "folder has its own sessions where Dure links the shared ones from the provider's home; leave them intact; " +
      "use another account or add a new one", { reasonCheck: "credential_overlay_wrong_type", alternative: "Spare-1" });
    expect(report.accountSwitch).toMatchObject({ state: "refused", execution: "refused", alternative: "Spare-1",
      error: { remoteCode: code, reasonCheck: "credential_overlay_wrong_type", alternative: "Spare-1" } });
    expect(text).toContain(`Switch to Spare-1: dure runs switch-account ${f.entry.name} --account Spare-1 --confirm-restart`);
    expect(text).toContain(`Sign in separately: dure accounts add ${f.entry.providerId} --name <new-name>`);
  });

  it("discloses an occupied target folder in preview before suggesting Apply and offers backend suggestion + separate sign-in (#3530)", async () => {
    const f = accountFixture("claude");
    f.backend.profile.expected.capabilities = [
      ...(f.backend.profile.expected.capabilities ?? []),
      "account_recovery.suggestion.v1",
    ];
    const request = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation === "provider_recovery.get") {
        const res = await request(backend, r);
        return {
          ...res,
          result: {
            ...res.result,
            profiles: [
              ...res.result.profiles,
              { schemaVersion: 1, providerId: f.entry.providerId, referenceId: "spare", credentialGeneration: "generation-3" },
            ],
            blockedProfiles: [
              {
                schemaVersion: 1,
                providerId: f.entry.providerId,
                referenceId: "work",
                credentialGeneration: "generation-2",
                check: "credential_overlay_wrong_type",
                entries: ["sessions"],
              },
            ],
          },
        };
      }
      if (r.operation === "agent_recovery.read" && r.body?.suggest === true) {
        return {
          result: {
            schemaVersion: 1,
            recovery: null,
            moves: [],
            suggestion: {
              schemaVersion: 1,
              providerId: f.entry.providerId,
              referenceId: "spare",
              credentialGeneration: "generation-3",
            },
          },
        };
      }
      return request(backend, r);
    });
    const report = await collectRunsCommand({
      ...f,
      opts: { ...f.opts, confirmRestart: false, backendSpecified: true, backend: f.backend.profile.id },
    });
    const text = formatRunsCommand(report);
    expect(report.accountSwitch).toMatchObject({
      ok: false,
      state: "refused",
      execution: "not_requested",
      alternative: "spare",
      blockedFolder: { check: "credential_overlay_wrong_type", names: ["sessions"], more: 0 },
      error: { remoteCode: "provider_credential_profile_unavailable", reasonCheck: "credential_overlay_wrong_type" },
    });
    expect(text).toContain("The account folder has its own sessions where Dure links the shared ones from the " +
      "provider's home; leave them intact; use another account or add a new one. Nothing was stopped or switched.");
    expect(text).toContain(`Switch to spare: dure runs switch-account ${f.entry.name} --account spare --backend ${f.backend.profile.id}`);
    expect(text).toContain(`Sign in separately: dure accounts add ${f.entry.providerId} --backend ${f.backend.profile.id} --name <new-name>`);
    expect(text).not.toContain("Apply:");
    expect(text).not.toContain("move them out of");
  });

  it("names any other check of the new account's folder a switch was refused for, and what fixes it (#2662)", async () => {
    const code = "provider_credential_profile_unavailable";
    const message = "provider_account_login_untrusted: This account's sign-in is not a private file of this user";
    const { f, report, text } = await switchRefused(code, undefined, message,
      { reasonCheck: "provider_account_login_untrusted" });
    expect(report.accountSwitch).toMatchObject({ state: "refused", execution: "refused",
      error: { remoteCode: code, reasonCheck: "provider_account_login_untrusted" } });
    expect(text).toContain(`${code}: The login of work can't be used on this backend: its sign-in is not a private ` +
      "file of this user, a link for example, so remove the account and add it again. Nothing was stopped or switched.");
    expect(text).toContain(`Try again: dure runs switch-account ${f.entry.name} --account work --confirm-restart`);
    expect(text).not.toContain("provider_account_login_untrusted");
    // A check this client doesn't word reads as the code alone did.
    for (const reasonCheck of ["provider_account_login_v9", "toString"]) {
      const other = await switchRefused(code, undefined, message, { reasonCheck });
      expect(other.text, reasonCheck).toContain(`${code}: The login of work can't be used on this backend, so ` +
        "nothing was stopped or switched.");
    }
  });

  it("says a switch whose login was refused is under way when the runtime shows it admitted (#2662, #2877)", async () => {
    // An older backend refuses that login after it admitted the switch, and
    // recovery finishes the switch once the login can be used.
    const { report, text } = await switchRefused("provider_credential_profile_unavailable", switchAt("admitted"));
    expect(report.accountSwitch).toMatchObject({ state: "waiting", execution: "admitted" });
    expect(text).toContain("The login of work can't be used on this backend yet. The switch is under way: Dure " +
      "finishes it on its own once that is resolved.");
    expect(text).toContain("Running the switch again is not needed.");
    expect(text).not.toContain("Try again");
  });

  it("says what an admitted switch waits on when the backend names its new login's check (#2662)", async () => {
    // A retry of a switch the backend already admitted names the check its
    // new login failed as the one the switch waits on, and the code alone.
    const code = "provider_credential_profile_unavailable";
    const { report, text } = await switchRefused(code, switchAt("admitted"), code,
      { pendingCheck: "credential_file_untrusted" });
    expect(report.accountSwitch).toMatchObject({ state: "waiting", execution: "admitted",
      error: { remoteCode: code, pendingCheck: "credential_file_untrusted" } });
    expect(text).toContain("The switch to work is under way. It finishes once the account's sign-in file is a " +
      "private file of the backend's user, not a link.");
    expect(text).toContain("Running the switch again is not needed.");
    expect(text).not.toContain("Nothing was");
    expect(text).not.toContain("Try again");
    // The backend names the check only for a switch it admitted, so a read
    // that failed takes its word.
    const unread = await switchRefused(code, (f) => { throw new Error(`read failed for ${f.entry.agentId}`); }, code,
      { pendingCheck: "credential_file_untrusted" });
    expect(unread.report.accountSwitch).toMatchObject({ state: "waiting", execution: "admitted" });
    expect(unread.text).toContain("The switch to work is under way.");
    // A check this client doesn't word reads as before.
    for (const pendingCheck of ["provider_account_login_v9", "toString"]) {
      const other = await switchRefused(code, switchAt("admitted"), code, { pendingCheck });
      expect(other.text, pendingCheck).toContain("The login of work can't be used on this backend yet. The switch " +
        "is under way: Dure finishes it on its own once that is resolved.");
    }
  });

  it("says a switch parked for repair when the read after its refusal shows it so (#2662)", async () => {
    const { report, text } = await switchRefused("provider_credential_profile_unavailable", switchAt("repair_required"));
    expect(report.accountSwitch).toMatchObject({ state: "exited", execution: "failed",
      continuation: { resume: ["runs", "resume", report.accountSwitch.agentId, "--confirm-restart", "--backend", "local", "--json"] } });
    expect(text).toContain("Resume restarts this Agent on its previous account with the same conversation");
  });

  it("completes a switch the read after its refusal finds done, through an answered switch's checks (#2662)", async () => {
    const { f, report } = await switchRefused("provider_credential_profile_unavailable", selected(work));
    expect(report.accountSwitch).toMatchObject({ ok: true, state: "completed", execution: "completed",
      conversationId: "conversation-1" });
    expect(report.accountSwitch.result).toEqual({ schemaVersion: 1, receipt: selected(work)(f).receipt });
  });

  it.each([
    ["another change since, on the account it had", (f) => selected(f.runtime.receipt.executionProfile)(f)],
    ["the account selected in another mode", selected(work, "structured_protocol")],
    ["its login registered again while it is under way, which nothing ends", switchAt("admitted"),
      "provider_credential_profile_stale_generation"],
  ])("keeps a switch unconfirmed when the read after its refusal shows %s (#2662)", async (_, after, code = "provider_credential_profile_unavailable") => {
    const { report, text } = await switchRefused(code, after);
    expect(report.accountSwitch).toMatchObject({ state: "unconfirmed", execution: "unconfirmed", error: { remoteCode: code } });
    expect(text).toContain("The switch may have happened.");
    expect(text).not.toContain("under way");
  });

  it("says a switch the backend still drives for no login of its own is under way, as the app does (#2662)", async () => {
    const code = "agent_runtime_transition_store_failed";
    const { report, text } = await switchRefused(code, switchAt("admitted"));
    expect(report.accountSwitch).toMatchObject({ state: "waiting", execution: "admitted", error: { remoteCode: code } });
    expect(report.accountSwitch.error.message).toBe("The switch is under way, and Dure keeps trying on its own.");
    expect(text).toContain("Running the switch again is not needed.");
    expect(text).not.toContain("The switch may have happened.");
    // As a restart the backend keeps trying, not as a failure.
    expect(runsCommandExitCode(report)).toBe(MANAGED_REHOST_RUNNING_EXIT_CODE);
  });

  it("names the session cron job that keeps an idle session busy and how to clear it", async () => {
    const f = accountFixture("claude");
    const request = f.requestBackend.getMockImplementation();
    const backgroundWork = {
      items: [], counts: { subagents: 0, workflows: 0, shells: 0, monitors: 0 }, truncated: false,
      scheduled: [
        { id: "e5a8992b", schedule: "41 * * * *", recurring: true, createdUnixMs: 7 },
        { id: "d6a2387a", schedule: "7 12 26 10 *", recurring: false, createdUnixMs: 6 },
      ],
    };
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation !== "agent_runtime.transition") return request(backend, r);
      throw new BackendTransportError("backend_transport_remote_error", { details: {
        code: "agent_runtime_source_busy", disposition: "retry_same", reasonCode: "agent_background_work",
        backgroundWork } });
    });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report.accountSwitch).toMatchObject({ state: "refused", error: { backgroundWork } });
    const text = formatRunsCommand(report);
    expect(text).not.toContain("Still running in the session");
    expect(text).toContain("Scheduled in the session (1 recurring, 1 one-time):\n" +
      "  cron e5a8992b: 41 * * * * (recurring)\n  cron d6a2387a: 7 12 26 10 * (one-time)");
    expect(text).toContain("CronDelete");
    expect(text).toContain(`Retry once the session is idle: dure runs switch-account ${f.entry.name} --account work --confirm-restart`);
  });

  it("blames and lists a schedule only when the session Host says nothing else holds it", () => {
    const scheduled = [{ id: "e5a8992b", schedule: "41 * * * *", recurring: true, createdUnixMs: 7 }];
    const message = (reasonCode, scheduledOnly) => withSourceBusyGuidance({ remoteCode: "agent_runtime_source_busy",
      reasonCode, backgroundWork: { items: [], counts: {}, truncated: false, scheduled,
        ...(scheduledOnly === undefined ? {} : { scheduledOnly }) } }, "claude", "native_cli").message;
    expect(message("agent_background_work", true)).toContain("CronDelete");
    expect(message("agent_background_work", true)).toContain("cron e5a8992b");
    // Work the provider's records do not list, such as an MCP task, or a turn:
    // cron jobs are neither blamed nor listed (#4644).
    for (const text of [message("agent_background_work", false), message("agent_working", undefined)]) {
      expect(text).not.toContain("CronDelete");
      expect(text).not.toContain("Scheduled in the session");
      expect(text).not.toContain("cron e5a8992b");
    }
    // An older session Host cannot say: the records decide, as before.
    expect(message("agent_background_work", undefined)).toContain("CronDelete");
    expect(message("agent_background_work", undefined)).toContain("cron e5a8992b");
  });

  it("lists only running work and omits cron jobs while other work holds the switch", async () => {
    const f = accountFixture("claude");
    const request = f.requestBackend.getMockImplementation();
    const backgroundWork = {
      items: [{ id: "shell-1", kind: "shell", label: "Run the release checks", startedUnixMs: 9 }],
      counts: { subagents: 0, workflows: 0, shells: 1, monitors: 0 }, truncated: false,
      scheduled: [{ id: "e5a8992b", schedule: "41 * * * *", recurring: true, createdUnixMs: 7 }],
    };
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation !== "agent_runtime.transition") return request(backend, r);
      throw new BackendTransportError("backend_transport_remote_error", { details: {
        code: "agent_runtime_source_busy", disposition: "retry_same", reasonCode: "agent_background_work",
        backgroundWork } });
    });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    const text = formatRunsCommand(report);
    expect(text).not.toContain("CronDelete");
    expect(text).not.toContain("Scheduled in the session");
    expect(text).not.toContain("cron e5a8992b");
    expect(text).toContain("Still running in the session (1 shell):\n  shell shell-1: Run the release checks");
  });

  it("refuses a Chat-mode switch while background work runs, without the terminal-only hint", async () => {
    const f = accountFixture("claude", "local", "structured_protocol");
    const request = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation !== "agent_runtime.transition") return request(backend, r);
      throw new BackendTransportError("backend_transport_remote_error", { details: {
        code: "agent_runtime_source_busy", disposition: "retry_same", reasonCode: "agent_background_work" } });
    });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report.accountSwitch).toMatchObject({ state: "refused", execution: "refused",
      error: { remoteCode: "agent_runtime_source_busy", reasonCode: "agent_background_work" } });
    expect(report.accountSwitch.continuation.start).toContain("chat");
    const { message } = report.accountSwitch.error;
    expect(message).toContain("turn ended, but background work it started");
    expect(message).toContain("Nothing was stopped or switched.");
    expect(message).not.toContain("Move to background and exit");
  });

  it.each([
    ["claude", "agent_working", "a running turn, or background shells, subagents or scheduled wakeups", true],
    ["claude", "agent_background_work", "turn ended, but background work it started", true],
    ["claude", "agent_attention_required", "waiting for an approval or an answer", false],
    ["codex", "agent_working", "a running turn, or background shells", false],
    ["claude", undefined, "busy or has unsent input", false],
  ])("explains a %s busy refusal (%s) as refused, with the same command to retry and no uncertainty", async (provider, reasonCode, reason, claudeHint) => {
    const f = accountFixture(provider);
    const request = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation !== "agent_runtime.transition") return request(backend, r);
      throw new BackendTransportError("backend_transport_remote_error", { details: {
        code: "agent_runtime_source_busy", disposition: "retry_same", ...(reasonCode ? { reasonCode } : {}) } });
    });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "refused", execution: "refused",
      error: { remoteCode: "agent_runtime_source_busy", ...(reasonCode ? { reasonCode } : {}) } } });
    const { error, continuation } = report.accountSwitch;
    expect(error.message).toContain(reason);
    expect(error.message).toContain("Nothing was stopped or switched.");
    expect(error.message.includes("Move to background and exit")).toBe(claudeHint);
    expect(continuation.retry).toEqual(continuation.start);
    const text = formatRunsCommand(report);
    expect(text).toContain(`(refused)`);
    expect(text).toContain(`agent_runtime_source_busy${reasonCode ? ` (${reasonCode})` : ""}: `);
    expect(text).toContain(`Retry once the session is idle: dure runs switch-account ${f.entry.name} --account work --confirm-restart`);
    expect(text).toContain(`Or wait and switch as soon as it is idle: dure runs switch-account ${f.entry.name} --account work --confirm-restart --when-idle`);
    expect(text).not.toContain("After an uncertain response");
    expect(operations(f)).toEqual([...switchReads(), "agent_runtime.transition"]);
  });

  it.each(["transitioning", "closed", "unmanaged"])("does not switch an unconfirmed %s runtime", async (state) => {
    const f = accountFixture();
    f.runtime.state = state;
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report.ok).toBe(false);
    expect(f.requestBackend).toHaveBeenCalledTimes(2);
  });

  describe("an Agent whose backend showed no runtime selection (#2921)", () => {
    const unmanaged = (f) => ({ schemaVersion: 1, state: "unmanaged", agentId: f.entry.agentId });
    /** A stopped Agent: switch and resume restart it, each through one transition. */
    const stopped = (f) => ({ schemaVersion: 1, state: "closed", agentId: f.entry.agentId, operationId: "close-operation",
      stage: "stopped", projectionContext: f.runtime.projectionContext, source: { selectionRevision: 1,
        interactionProfile: "native_cli", launchSelection: { model: null, effort: null, permissionMode: "skip_permissions" } } });
    /** accountFixture whose runtime reads answer `answers` in turn, the last one from then on. */
    function readsInTurn(answers, launchState = "succeeded") {
      const f = accountFixture();
      f.entry.launchState = launchState;
      const request = f.requestBackend.getMockImplementation();
      let reads = 0;
      f.requestBackend.mockImplementation(async (backend, r) => {
        if (r.operation !== "agent_runtime.projection.inspect") return request(backend, r);
        const answer = answers(f)[Math.min(reads++, answers(f).length - 1)];
        if (answer instanceof Error) throw answer;
        return { result: answer };
      });
      return { ...f, run: vi.fn() };
    }
    const ACTIONS = {
      "switch-account": { code: "account_switch_source_unavailable",
        opts: (f, confirmRestart) => ({ rest: ["switch-account", f.entry.name], account: "work", confirmRestart }) },
      resume: { code: "rehost_native_source_unavailable",
        opts: (f, confirmRestart) => ({ rest: ["resume", f.entry.name], confirmRestart }) },
    };
    const cases = Object.keys(ACTIONS).flatMap((action) => [[action, false], [action, true]]);
    const READ_TWICE = ["agent_spawn.list", "agent_runtime.projection.inspect", "agent_runtime.projection.inspect"];
    const transitions = (f) => operations(f).filter((operation) => operation === "agent_runtime.transition");

    it("--when-idle on a stopped Agent, which is asked once, sends nothing once Ctrl-C came before that (#3902)", async () => {
      const f = readsInTurn((f) => [stopped(f)]);
      const aborted = new AbortController();
      aborted.abort();
      const report = await collectRunsCommand({ ...f, environment: {}, errorOutput: () => {}, signal: aborted.signal,
        opts: { ...ACTIONS["switch-account"].opts(f, true), whenIdle: true } });
      expect(transitions(f)).toHaveLength(0);
      expect(report.accountSwitch).toMatchObject({ state: "refused", waited: { outcome: "interrupted", tries: 0 },
        error: { code: "account_switch_interrupted" } });
      expect(runsCommandExitCode(report)).toBe(130);
    });

    it.each(cases)("%s (confirm %s) reads an unmanaged Agent once more and goes on with the stopped runtime it finds",
      async (action, confirmRestart) => {
        const f = readsInTurn((f) => [unmanaged(f), stopped(f)]);
        const report = await collectRunsCommand({ ...f, opts: ACTIONS[action].opts(f, confirmRestart) });
        const outcome = report.accountSwitch ?? report.recovery;
        expect(report.ok).toBe(true);
        expect(outcome.state).toBe(confirmRestart ? "completed" : "preview");
        expect(operations(f).slice(0, 3)).toEqual(READ_TWICE);
        expect(operations(f).filter((operation) => operation === "agent_runtime.projection.inspect")).toHaveLength(2);
        // The original preview, or its one confirmation, fenced to what the second read found.
        expect(transitions(f)).toHaveLength(confirmRestart ? 1 : 0);
        if (confirmRestart) expect(f.requestBackend.mock.calls.at(-1)[1].body.expectedSourceRevision).toBe(1);
        expect(f.run).not.toHaveBeenCalled();
      });

    it("switches a running Agent found by the second read on the conversation that read names", async () => {
      const f = readsInTurn((f) => [unmanaged(f), f.runtime]);
      const preview = await collectRunsCommand({ ...f, opts: ACTIONS["switch-account"].opts(f, false) });
      expect(preview.accountSwitch).toMatchObject({ state: "preview", source: "running", conversationId: "conversation-1" });
      expect(operations(f)).toEqual(["agent_spawn.list", "agent_runtime.projection.inspect", ...switchReads().slice(1)]);
      const g = readsInTurn((g) => [unmanaged(g), g.runtime]);
      const applied = await collectRunsCommand({ ...g, opts: ACTIONS["switch-account"].opts(g, true) });
      expect(applied.accountSwitch).toMatchObject({ state: "completed", conversationId: "conversation-1" });
      expect(operations(g).slice(0, 3)).toEqual(READ_TWICE);
      expect(transitions(g)).toHaveLength(1);
    });

    it("does not call a switch done when the backend answers for another conversation than the second read named", async () => {
      const f = readsInTurn((f) => {
        const later = structuredClone(f.runtime);
        later.receipt.providerConversationRef = "conversation-2";
        return [unmanaged(f), later];
      });
      const preview = await collectRunsCommand({ ...f, opts: ACTIONS["switch-account"].opts(f, false) });
      expect(preview.accountSwitch).toMatchObject({ state: "preview", conversationId: "conversation-2" });
      // This backend's receipt keeps conversation-1.
      const applied = await collectRunsCommand({ ...f, opts: ACTIONS["switch-account"].opts(f, true) });
      expect(applied).toMatchObject({ ok: false, accountSwitch: { state: "unconfirmed",
        error: { code: "account_switch_receipt_mismatch" } } });
    });

    it.each(cases)("%s (confirm %s) reads an Agent with a runtime only once", async (action, confirmRestart) => {
      const f = readsInTurn((f) => [stopped(f), unmanaged(f)]);
      const report = await collectRunsCommand({ ...f, opts: ACTIONS[action].opts(f, confirmRestart) });
      expect(report.ok).toBe(true);
      expect(operations(f).filter((operation) => operation === "agent_runtime.projection.inspect")).toHaveLength(1);
    });

    it.each([
      ["applying", "Its launch has not recorded one yet and goes on by itself; try again once dure runs show " +
        "{name} --backend local names its runtime."],
      ["ready_to_succeed", "goes on by itself"],
      ["inspect_before_retry", "Its launch stopped (inspect_before_retry) before it recorded one; dure runs show " +
        "{name} --backend local names the stage and the error."],
      // As a launch that stopped at its sign-in: no account is read or switched to instead.
      ["retry_required", "Its launch stopped (retry_required)"],
      ["prompt_delivery_uncertain", "Its launch stopped (prompt_delivery_uncertain)"],
      ["failed", "Its launch stopped (failed)"],
      ["manual_intervention_required", "Its launch stopped (manual_intervention_required)"],
      ["succeeded", "Its launch succeeded, so it may run on another backend: select that one with --backend."],
    ])("refuses an Agent still unmanaged at the second read, after a launch that is %s, and changes nothing",
      async (launchState, reason) => {
        for (const [action, confirmRestart] of cases) {
          const f = readsInTurn((f) => [unmanaged(f)], launchState);
          const report = await collectRunsCommand({ ...f, opts: ACTIONS[action].opts(f, confirmRestart) });
          expect(report).toMatchObject({ ok: false, run: { agentId: f.entry.agentId }, error: { code: ACTIONS[action].code } });
          expect(report.error.message).toContain(`Backend local has no runtime recorded for ${f.entry.agentId}, also when ` +
            "read again, so nothing was stopped, started or switched.");
          expect(operations(f)).toEqual(READ_TWICE);
          expect(f.run).not.toHaveBeenCalled();
          const text = formatRunsCommand(report);
          expect(text).toContain(reason.replaceAll("{name}", f.entry.name));
          expect(text).not.toContain(`${f.entry.agentId},`);
          // Text names the Agent by one short ID (#2924); --json keeps the whole one.
          expect(text.split("\n")).toContain(`ID: ${f.entry.agentId.slice("agent-".length, "agent-".length + 8)}`);
        }
      });

    it.each(cases)("%s (confirm %s) changes nothing when the backend can't be reached for the second read",
      async (action, confirmRestart) => {
        const f = readsInTurn((f) => [unmanaged(f), new BackendTransportError("backend_transport_unavailable")]);
        const report = await collectRunsCommand({ ...f, opts: ACTIONS[action].opts(f, confirmRestart) });
        expect(report).toMatchObject({ ok: false, error: { code: "backend_transport_unavailable" } });
        expect(operations(f)).toEqual(READ_TWICE);
        expect(f.run).not.toHaveBeenCalled();
      });

    it.each(cases)("%s (confirm %s) keeps an Agent that was removed meanwhile removed", async (action, confirmRestart) => {
      const f = readsInTurn((f) => [unmanaged(f), { ...stopped(f), closedBy: "agent_removal",
        providerConversationRef: "conversation-closed" }]);
      const report = await collectRunsCommand({ ...f, opts: ACTIONS[action].opts(f, confirmRestart) });
      expect(report).toMatchObject({ ok: false, error: { code: ACTIONS[action].code } });
      expect(report.error.message).toContain("cannot restart in place");
      expect(transitions(f)).toEqual([]);
      expect(f.run).not.toHaveBeenCalled();
    });

    it.each(cases)("%s (confirm %s) acts on no runtime the second read gives for another Agent", async (action, confirmRestart) => {
      const f = readsInTurn((f) => [unmanaged(f), { ...stopped(f), agentId: "agent-other" }]);
      const report = await collectRunsCommand({ ...f, opts: ACTIONS[action].opts(f, confirmRestart) });
      expect(report).toMatchObject({ ok: false, error: { code: "runtime_response_invalid" } });
      expect(operations(f)).toEqual(READ_TWICE);
      expect(f.run).not.toHaveBeenCalled();
    });

    it("does not switch a runtime of another provider that the second read finds", async () => {
      const f = readsInTurn((f) => {
        const codex = structuredClone(f.runtime);
        codex.receipt.providerId = "codex";
        codex.projectionContext.agent.providerId = "codex";
        return [unmanaged(f), codex];
      });
      const report = await collectRunsCommand({ ...f, opts: ACTIONS["switch-account"].opts(f, true) });
      expect(report).toMatchObject({ ok: false, error: { code: "account_switch_source_unavailable" } });
      expect(report.error.message).not.toContain("no runtime recorded");
      expect(operations(f)).toEqual(READ_TWICE);
    });

    it("keeps the requested account when the second read finds a runtime but that account has no sign-in there", async () => {
      const f = readsInTurn((f) => [unmanaged(f), f.runtime]);
      const report = await collectRunsCommand({ ...f, opts: { ...ACTIONS["switch-account"].opts(f, true), account: "personal" } });
      expect(report).toMatchObject({ ok: false, accountSwitch: { account: "personal" },
        error: { code: "account_switch_account_unavailable" } });
      expect(transitions(f)).toEqual([]);
    });
  });

  /** A switch backend that refuses each Apply with the next busy reason, then admits it. */
  function busyThenAdmitted(f, reasons, backgroundWork) {
    const request = f.requestBackend.getMockImplementation();
    const transitions = [];
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation !== "agent_runtime.transition") return request(backend, r);
      transitions.push(r);
      const reasonCode = reasons[transitions.length - 1];
      if (reasonCode === undefined) return request(backend, r);
      throw new BackendTransportError("backend_transport_remote_error", { details: {
        code: "agent_runtime_source_busy", disposition: "retry_same", reasonCode,
        ...(backgroundWork ? { backgroundWork } : {}) } });
    });
    return transitions;
  }

  /** A backend that keeps a switch for its Agent's rest (#3902). While the
   * Agent is `busy` with a reason, an Apply that carries `atRest` is answered
   * that it waits, and the runtime shows the change until `rests()` makes it.
   * One request replaces the change it names, and one for what the Agent runs
   * on removes it. `asks` are the requests that carried `atRest`, and
   * `backgroundWork` is what the answer names as held by its provider. */
  function keepsForRest(f, busy = "agent_working", backgroundWork) {
    // `busy: null` is an Agent at rest.
    const request = f.requestBackend.getMockImplementation();
    const kept = { busy, backgroundWork, asks: [], holdReads: 0, change: undefined, target: undefined, changes: 0 };
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation === "agent_runtime.projection.inspect") {
        const answer = await request(backend, r);
        return kept.change ? { result: { ...answer.result, atRest: kept.change } } : answer;
      }
      if (r.operation === "agent_runtime.at_rest.inspect") {
        kept.holdReads += 1;
        if (kept.cannotSay) {
          throw new BackendTransportError("backend_transport_remote_error", { details: { code: "backend_operation_unsupported" } });
        }
        return { result: { schemaVersion: 1, ...(kept.busy ? { reasonCode: kept.busy } : {}),
          ...(kept.backgroundWork ? { backgroundWork: kept.backgroundWork } : {}),
          ...(kept.backgroundProcesses ? { backgroundProcesses: kept.backgroundProcesses, moreBackgroundProcesses: kept.more } : {}) } };
      }
      if (r.operation !== "agent_runtime.transition" || !r.body.atRest) return request(backend, r);
      kept.asks.push(r);
      const { atRest, targetExecutionProfile: target, targetLaunchSelection: launch } = r.body;
      if (kept.change?.changeId !== atRest.replaces) {
        throw new BackendTransportError("backend_transport_remote_error",
          { details: { code: "agent_runtime_transition_conflict", disposition: "terminal" } });
      }
      if (!target || sameAgentExecutionProfile(f.runtime.receipt.executionProfile, target)) {
        kept.change = undefined;
        return { result: { schemaVersion: 1, receipt: f.runtime.receipt } };
      }
      kept.change = undefined;
      if (!kept.busy) return request(backend, r);
      kept.target = target;
      kept.change = { changeId: `change-${++kept.changes}`, askedRevision: r.body.expectedSourceRevision,
        choice: { account: { id: target.reference_id ?? null }, ...(launch ? { model: { id: launch.model ?? null } } : {}) },
        askedAtMs: 0, deadlineMs: atRest.withinMs };
      return { result: { schemaVersion: 1, atRest: kept.change, reasonCode: kept.busy,
        ...(kept.backgroundWork ? { backgroundWork: kept.backgroundWork } : {}) } };
    });
    // The Agent rests, and its backend makes the switch.
    kept.rests = () => {
      f.runtime.receipt = { ...f.runtime.receipt, selectionRevision: f.runtime.receipt.selectionRevision + 1,
        executionProfile: kept.target };
      kept.change = undefined;
    };
    return kept;
  }

  it("--when-idle asks once: the backend keeps the switch, and the command reads the runtime until it is made (#3902)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const clock = fakeClock();
    const errorOutput = vi.fn();
    let pauses = 0;
    // The session rests during the third pause.
    const pause = async (ms) => { await clock.sleep(ms); if (++pauses === 3) kept.rests(); };
    const report = await collectRunsCommand({ ...f, now: clock.now, pause, errorOutput, environment: {},
      opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(report).toMatchObject({ ok: true, accountSwitch: { state: "completed", execution: "completed",
      waited: { outcome: "answered", tries: 1, waitedMs: 2_000 + 5_000 + 10_000, reasonCode: "agent_background_work" } } });
    expect(runsCommandExitCode(report)).toBe(0);
    // One request, which only a backend that keeps a change gets. The time
    // the command waits is the change's deadline.
    expect(operations(f).filter((operation) => operation === "agent_runtime.transition")).toHaveLength(1);
    expect(kept.asks[0].body).toMatchObject({ expectedSourceRevision: 1, atRest: { withinMs: 86_400_000 },
      targetExecutionProfile: { reference_id: "work" } });
    expect(kept.asks[0].body.atRest).not.toHaveProperty("replaces");
    expect(kept.asks[0].requiredCapabilities).toEqual(["agent_runtime.transition", AT_REST]);
    // What it waits on is said once.
    expect(errorOutput).toHaveBeenCalledTimes(1);
    const said = errorOutput.mock.calls[0][0];
    expect(said).toContain(`${f.entry.name}: waiting to switch to account work until the session is idle`);
    expect(said).toContain("agent_runtime_source_busy (agent_background_work): The session's turn ended");
    expect(said).toContain("It is made as soon as the session is idle, and this command waits for that.");
    expect(said).toContain("Ctrl-C stops waiting and takes it back.");
    expect(said).not.toContain("run the same command again");
    expect(formatRunsCommand(report)).toContain("Waited 17s while the session was busy.");
  });

  it.each([
    ["names the background work it waits for", { items: [{ id: "shell-1", kind: "shell", label: "Run the release checks",
      startedUnixMs: 5 }], counts: { subagents: 0, workflows: 0, shells: 1, monitors: 0 }, truncated: false }, true],
    ["leaves out background work it can't read", { items: "shell-1" }, false],
  ])("--when-idle %s (#2961)", async (_label, backgroundWork, named) => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work", backgroundWork);
    const clock = fakeClock();
    const errorOutput = vi.fn();
    const pause = async (ms) => { await clock.sleep(ms); kept.rests(); };
    const report = await collectRunsCommand({ ...f, now: clock.now, pause, errorOutput, environment: {},
      opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(report).toMatchObject({ ok: true, accountSwitch: { state: "completed" } });
    const said = errorOutput.mock.calls[0][0];
    expect(said).toContain("agent_runtime_source_busy (agent_background_work): The session's turn ended");
    expect(said.includes("Still running in the session (1 shell):\n  shell shell-1: Run the release checks")).toBe(named);
  });

  const shell = (id, label) => ({ items: [{ id, kind: "shell", label, startedUnixMs: 5 }],
    counts: { subagents: 0, workflows: 0, shells: 1, monitors: 0 }, truncated: false });

  /** A --when-idle wait on `kept`'s backend. After each pause `then` gets the
   * minutes waited; the wait gives up after `minutes`. */
  async function waitMinutes(f, minutes, then) {
    const clock = fakeClock();
    const errorOutput = vi.fn();
    const pause = async (ms) => { await clock.sleep(ms); then(clock.now() / 60_000); };
    const report = await collectRunsCommand({ ...f, now: clock.now, pause, errorOutput, environment: {},
      opts: { ...f.opts, confirmRestart: true, whenIdle: true, timeout: String(minutes * 60) } });
    return { report, said: errorOutput.mock.calls.map(([line]) => line) };
  }

  it("--when-idle reads after ten minutes what holds the switch by then, and asks for nothing (#2961)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_working");
    // The turn ends after a minute, and a shell it started runs on.
    const { report, said } = await waitMinutes(f, 60, (waited) => {
      if (waited >= 1) Object.assign(kept, { busy: "agent_background_work", backgroundWork: shell("shell-1", "Run the release checks") });
      if (waited >= 15 && kept.change) kept.rests();
    });
    expect(said).toHaveLength(2);
    expect(said[0]).toContain("(agent_working)");
    expect(said[1]).toContain("(agent_background_work)");
    expect(said[1]).toContain("shell shell-1: Run the release checks");
    // A request could switch an Agent that ended meanwhile: only the first is one.
    expect(kept.asks).toHaveLength(1);
    expect(kept.holdReads).toBe(1);
    expect(report).toMatchObject({ ok: true, accountSwitch: { state: "completed", waited: { outcome: "answered", tries: 1,
      reasonCode: "agent_background_work" } } });
  });

  it.each([
    ["the same work holds it", () => {}, 1],
    ["other work holds it since", (kept) => { kept.backgroundWork = shell("shell-2", "Watch the logs"); }, 2],
    ["the work can't be named any more", (kept) => { kept.backgroundWork = undefined; }, 1],
    ["nothing names what holds it", (kept) => { kept.busy = undefined; }, 1],
    ["its backend can't be asked", (kept) => { kept.cannotSay = true; }, 1],
  ])("--when-idle speaks up again only for something new: %s (#2961)", async (_label, change, notices) => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work", shell("shell-1", "Run the release checks"));
    const { report, said } = await waitMinutes(f, 25, (waited) => { if (waited >= 1) change(kept); });
    expect(said).toHaveLength(notices);
    expect(kept.holdReads).toBe(2);
    // The switch waits on whatever the read says, until the time is up.
    expect(report.accountSwitch).toMatchObject({ waited: { outcome: "timed_out", tries: 1 } });
  });

  const LEAVES_WORK = "agent_runtime.hibernate.wake_after_stop.stop_background.v1";

  /** A backend that also restarts over background work: the change waits
   * on, and the restarted session is at rest. */
  function leavesWork(f, kept, refusal) {
    f.backend.profile.expected.capabilities.push(LEAVES_WORK);
    const answer = f.requestBackend.getMockImplementation();
    const restarts = [];
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation !== "agent_runtime.hibernate") return answer(backend, r);
      restarts.push(r);
      if (refusal) throw refusal;
      f.runtime.receipt = { ...f.runtime.receipt, selectionRevision: f.runtime.receipt.selectionRevision + 1 };
      Object.assign(kept, { busy: null, backgroundWork: undefined });
      return { result: f.runtime };
    });
    return restarts;
  }

  it("--when-idle offers after ten minutes to go on without the work it names, once (#2961)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work", shell("shell-1", "Run the release checks"));
    const restarts = leavesWork(f, kept);
    const { said } = await waitMinutes(f, 45, () => {});
    const offer = "To switch without that work, press Ctrl-C and run: " +
      `dure runs switch-account ${f.entry.agentId} --account work ` +
      "--confirm-restart --when-idle --timeout 2700 --without-background-work shell-1 --backend local";
    // The first notice comes at once, when waiting is still the answer.
    expect(said).toHaveLength(2);
    expect(said[0]).not.toContain("--without-background-work");
    expect(said[1]).toContain(offer);
    // An offer restarts nothing.
    expect(restarts).toEqual([]);
  });

  it.each([
    ["some of it has no name here", (f, kept) => { kept.backgroundWork.counts.shells = 20; }],
    ["its backend can't", (f) => { f.backend.profile.expected.capabilities = [AT_REST]; }],
  ])("--when-idle offers nothing where %s (#2961)", async (_label, change) => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work", shell("shell-1", "Run the release checks"));
    leavesWork(f, kept);
    change(f, kept);
    const { said } = await waitMinutes(f, 45, () => {});
    expect(said.join("\n")).not.toContain("--without-background-work");
  });

  /** The same wait by a person who agreed to go on without `ids`. */
  const waitWithout = (f, ids, minutes, then) =>
    waitMinutes({ ...f, opts: { ...f.opts, withoutWork: ids } }, minutes, then);

  it("--without-background-work leaves the named work by one restart, and the switch follows (#2961)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work", shell("shell-1", "Run the release checks"));
    const restarts = leavesWork(f, kept);
    const { report } = await waitWithout(f, ["shell-1"], 60, () => { if (restarts.length && kept.change) kept.rests(); });
    expect(report).toMatchObject({ ok: true, accountSwitch: { state: "completed", leftWork: [{ id: "shell-1" }] } });
    expect(restarts).toHaveLength(1);
    expect(restarts[0].body).toEqual({ schemaVersion: 1, agentId: f.entry.agentId, expectedSourceRevision: 1,
      wakeAfterStop: true, stopBackgroundWork: true });
    expect(restarts[0].requiredCapabilities).toContain(LEAVES_WORK);
    expect(formatRunsCommand(report)).toContain("Went on without background work: shell shell-1: Run the release checks\nA script it started may still run.");
  });

  const process = (processId, program = "node") => ({ processId, startTime: `${processId}0`, program });

  it("--when-idle names the processes the restart stops, and its command carries them (#4681)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work", shell("shell-1", "Run the release checks"));
    leavesWork(f, kept);
    kept.backgroundProcesses = [4242, 4243, 4244, 4245, 4246, 4247, 4248, 4249, 4250].map((id) => process(id));
    kept.more = 5;
    const { said } = await waitMinutes(f, 45, () => {});
    expect(said[1]).toContain("--without-background-work shell-1 --stop-processes '4242:42420,4243:42430,");
    expect(said[1]).toContain("4250:42500' --backend local");
    expect(said[1]).toContain("Dure stops these processes it started: node (4242), node (4243), ");
    expect(said[1]).toContain("node (4249), node (4250). 5 more aren't stopped. Any other script it started may run on by itself.");
  });

  it.each([
    ["a list it can't read whole", [process(4242), { processId: 4243, startTime: 7, program: "node" }]],
    ["a program that isn't a plain name", [process(4242, "node --token hunter2")]],
    ["none, as an older backend does", undefined],
  ])("--when-idle names no process where the backend answers %s (#4681)", async (_label, processes) => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work", shell("shell-1", "Run the release checks"));
    leavesWork(f, kept);
    kept.backgroundProcesses = processes;
    const { said } = await waitMinutes(f, 45, () => {});
    expect(said[1]).toContain("--without-background-work shell-1 --backend local");
    expect(said[1]).toContain("A script it started may run on by itself.");
    expect(said[1]).not.toContain("hunter2");
  });

  it("--stop-processes carries exactly the list the person agreed to, and the report says what became of it (#4681)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work", shell("shell-1", "Run the release checks"));
    const restarts = leavesWork(f, kept);
    // One more started since: it was never named to the person.
    kept.backgroundProcesses = [process(4242), process(4243), process(4300)];
    const answer = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (backend, r) => {
      const { result } = await answer(backend, r);
      return { result: r.operation === "agent_runtime.hibernate" ? { ...result, agreedProcesses: {
        stopped: [{ processId: 4242, program: "node" }], stillRunning: [{ processId: 4243, program: "node" }], others: [{ processId: 4300, program: "node" }], notice: " told" } } : result };
    });
    const opts = parseRunsOptions(["switch-account", f.entry.name, "--account", "work", "--confirm-restart", "--when-idle",
      "--without-background-work", "shell-1", "--stop-processes", "4242:42420,4243:42430"]);
    const { report } = await waitMinutes({ ...f, opts }, 60, () => { if (restarts.length && kept.change) kept.rests(); });
    expect(restarts).toHaveLength(1);
    expect(restarts[0].body).toEqual({ schemaVersion: 1, agentId: f.entry.agentId, expectedSourceRevision: 1,
      wakeAfterStop: true, stopBackgroundWork: true,
      stopProcesses: [{ processId: 4242, startTime: "42420" }, { processId: 4243, startTime: "42430" }] });
    expect(report).toMatchObject({ ok: true, accountSwitch: { agreedProcesses: { stopped: [{ processId: 4242 }] } } });
    expect(formatRunsCommand(report)).toContain("Went on without background work: shell shell-1: Run the release checks\n" +
      "Stopped its processes: node (4242).\nDure tried to stop these processes, but they still ran after the restart: node (4243).\n" +
      "Dure stopped none of these, and they still ran after the restart: node (4300).\nAny other script it started may still run.");
  });

  it("--stop-processes isn't sent to a backend that names no processes (#4681)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work", shell("shell-1", "Run the release checks"));
    const restarts = leavesWork(f, kept);
    const opts = { ...f.opts, withoutWork: ["shell-1"], stopProcesses: "4242:42420" };
    const { report } = await waitMinutes({ ...f, opts }, 60, () => { if (restarts.length && kept.change) kept.rests(); });
    expect(restarts[0].body).not.toHaveProperty("stopProcesses");
    expect(formatRunsCommand(report)).toContain("\nA script it started may still run.");
  });

  it("--stop-processes is refused without the work it belongs to and for anything but IDs with start times (#4681)", async () => {
    const f = accountFixture("claude");
    const run = (...extra) => collectRunsCommand({ ...f, opts: parseRunsOptions(["switch-account", f.entry.name, "--account", "work",
      "--confirm-restart", "--when-idle", ...extra]) });
    for (const extra of [["--stop-processes", "4242:1"], ...["", "4242", "node:1", "1:1", "0:1", "-7:1", "4242:x", "4242:1,"]
      .map((value) => ["--without-background-work", "shell-1", `--stop-processes=${value}`])]) {
      expect((await run(...extra)).error.code, extra.join(" ")).toBe("runs_request_invalid");
    }
  });

  it.each([
    ["other work runs too", "agent_background_work", ["shell-2"]],
    ["a turn runs", "agent_working", ["shell-1"]],
  ])("--without-background-work restarts nothing while %s (#2961)", async (_label, busy, ids) => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, busy, shell("shell-1", "Run the release checks"));
    const restarts = leavesWork(f, kept);
    const { report } = await waitWithout(f, ids, 5, () => {});
    expect(restarts).toEqual([]);
    expect(report.accountSwitch.waited).toMatchObject({ outcome: "timed_out" });
    expect(report.accountSwitch).not.toHaveProperty("leftWork");
  });

  it("--without-background-work waits on when the session is at work again by then (#2961)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work", shell("shell-1", "Run the release checks"));
    const restarts = leavesWork(f, kept, new BackendTransportError("backend_transport_remote_error", { details: {
      code: "agent_runtime_source_busy", disposition: "retry_same", reasonCode: "agent_working" } }));
    const { report, said } = await waitWithout(f, ["shell-1"], 60, () => { if (restarts.length === 2 && kept.change) kept.rests(); });
    expect(report).toMatchObject({ ok: true, accountSwitch: { state: "completed" } });
    expect(report.accountSwitch).not.toHaveProperty("leftWork");
    // The person already runs the command an offer would name.
    expect(said.join("\n")).not.toContain("--without-background-work");
  });

  /** The runtime of a restart whose session didn't start, from `when()` on. */
  function parksWhen(f, kept, when) {
    const inspect = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (backend, r) => r.operation === "agent_runtime.projection.inspect" && when()
      ? { result: { schemaVersion: 1, state: "transitioning", stage: "repair_required", agentId: f.entry.agentId,
        operationId: "restart-operation", journalRevision: 3, projectionContext: f.runtime.projectionContext,
        targetInteractionProfile: "native_cli", targetExecutionProfile: f.runtime.receipt.executionProfile,
        ...(kept.change ? { atRest: kept.change } : {}) } }
      : inspect(backend, r));
  }

  it("--without-background-work that gives up before it sees the restart fail still says so (#2961)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work", shell("shell-1", "Run the release checks"));
    const restarts = leavesWork(f, kept);
    // Ctrl-C comes in the pause in which the restart fails.
    const aborted = new AbortController();
    parksWhen(f, kept, () => aborted.signal.aborted);
    const { report } = await waitWithout({ ...f, signal: aborted.signal }, ["shell-1"], 5, () => { if (restarts.length) aborted.abort(); });
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "exited", leftWork: [{ id: "shell-1" }] } });
    expect(formatRunsCommand(report)).toContain("The session did not start again after its restart without the background work");
  });

  it.each([["never arrived", false], ["went through", true]])(
    "--without-background-work reads from the runtime whether an unanswered restart %s (#2961)", async (_label, through) => {
      const f = accountFixture("claude");
      const kept = keepsForRest(f, "agent_background_work", shell("shell-1", "Run the release checks"));
      const restarts = leavesWork(f, kept, new BackendTransportError("backend_transport_timeout"));
      const { report } = await waitWithout(f, ["shell-1"], 5, () => {
        if (!restarts.length || kept.busy === "agent_working") return;
        if (through) f.runtime.receipt = { ...f.runtime.receipt, selectionRevision: f.runtime.receipt.selectionRevision + 1 };
        kept.busy = "agent_working";
      });
      expect(report.accountSwitch.waited).toMatchObject({ outcome: "timed_out" });
      expect(Boolean(report.accountSwitch.leftWork)).toBe(through);
      expect(formatRunsCommand(report).includes("The session was restarted without the named background work")).toBe(through);
    });

  it.each(["answered", "lost"])("--without-background-work says so when the session doesn't start again (#2961): answer %s", async (answer) => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work", shell("shell-1", "Run the release checks"));
    const restarts = leavesWork(f, kept, answer === "lost" ? new BackendTransportError("backend_transport_timeout")
      : new BackendTransportError("backend_transport_remote_error", { details: { code: "agent_runtime_repair_required", disposition: "terminal" } }));
    parksWhen(f, kept, () => restarts.length);
    const { report } = await waitWithout(f, ["shell-1"], 60, () => {});
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "exited", leftWork: [{ id: "shell-1" }] } });
    expect(restarts).toHaveLength(1);
    // The next look sees it, and the command doesn't wait on for its time to run out.
    expect(report.accountSwitch.waited.waitedMs).toBeLessThan(60_000);
    const text = formatRunsCommand(report);
    expect(text).toContain("The session did not start again after its restart without the background work");
    expect(text).toContain("--confirm-restart");
    expect(text).not.toContain("Nothing was stopped");
  });

  it("--without-background-work that gives up after the restart doesn't say nothing was stopped (#2961)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work", shell("shell-1", "Run the release checks"));
    leavesWork(f, kept);
    const { report } = await waitWithout(f, ["shell-1"], 5, () => { kept.busy ??= "agent_working"; });
    expect(report.accountSwitch).toMatchObject({ waited: { outcome: "timed_out" }, leftWork: [{ id: "shell-1" }] });
    const text = formatRunsCommand(report);
    expect(text).toContain("The session was restarted without the named background work, on the account it had");
    expect(text).not.toContain("Nothing was stopped");
  });

  it("--without-background-work ends the wait on a backend that can't say what runs (#2961)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work", shell("shell-1", "Run the release checks"));
    const restarts = leavesWork(f, kept);
    kept.cannotSay = true;
    const { report } = await waitWithout(f, ["shell-1"], 60, () => {});
    expect(report.accountSwitch.error.message).toContain("is too old to leave background work behind for a switch");
    expect(restarts).toEqual([]);
    expect(kept.change).toBeUndefined();
  });

  it("--without-background-work takes the switch back when the restart is refused (#2961)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work", shell("shell-1", "Run the release checks"));
    leavesWork(f, kept, new BackendTransportError("backend_transport_remote_error", { details: {
      code: "agent_runtime_provider_conversation_unavailable", disposition: "terminal" } }));
    const { report } = await waitWithout(f, ["shell-1"], 60, () => {});
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "refused",
      error: { remoteCode: "agent_runtime_provider_conversation_unavailable" } } });
    expect(kept.change).toBeUndefined();
  });

  it("--without-background-work is refused before anything is asked where it can't work (#2961)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const { report } = await waitWithout(f, ["shell-1"], 5, () => {});
    expect(report).toMatchObject({ ok: false, error: { code: "backend_transport_profile_capability_missing" } });
    expect(kept.asks).toEqual([]);
    const parse = (...extra) => collectRunsCommand({ ...f, opts: parseRunsOptions(["switch-account", f.entry.name, "--account", "work", "--confirm-restart", ...extra]) });
    for (const extra of [["--without-background-work", "shell-1"], ["--when-idle", "--without-background-work", ""], ["--when-idle", "--without-background-work", "a b"]]) {
      expect((await parse(...extra)).error.code).toBe("runs_request_invalid");
    }
  });

  /** The Host shows the Agent's terminal session as it is now: running, or
   * ended once `ends()` was called, when nothing is busy any more. */
  function showsSession(f, kept) {
    const answer = f.requestBackend.getMockImplementation();
    let health = "healthy";
    f.requestBackend.mockImplementation(async (backend, r) => r.operation === SHOW
      ? { result: { schemaVersion: 1, session: { ...sessionRow(r.body.sessionId, r.body.workspaceId), health,
        ...(health === "exited" ? { lifecycle: "exited" } : {}) } } }
      : answer(backend, r));
    return { ends: () => { health = "exited"; kept.busy = null; } };
  }

  it("--when-idle makes the switch itself once the session has ended (#2961)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const session = showsSession(f, kept);
    // The backend starts no Agent for a change that waits. A model picked in
    // the app meanwhile waits in the same change.
    const { report } = await waitMinutes(f, 60, (waited) => {
      if (kept.change?.changeId === "change-1") {
        f.runtime.receipt.launchSelection = { model: null, effort: null, permissionMode: "default" };
        kept.change = { ...kept.change, changeId: "from-the-app", choice: { ...kept.change.choice, model: { id: "opus" } } };
      }
      if (waited >= 1) session.ends();
    });
    expect(report).toMatchObject({ ok: true, accountSwitch: { state: "completed", waited: { outcome: "answered", tries: 2 } } });
    expect(report.accountSwitch.waited.waitedMs).toBeLessThan(2 * 60_000);
    // One request, in the place of the change that waited, with all it held.
    expect(kept.asks).toHaveLength(2);
    expect(kept.asks[1].body).toMatchObject({ expectedSourceRevision: 1, atRest: { replaces: "from-the-app" },
      targetExecutionProfile: { reference_id: "work" }, targetLaunchSelection: { model: "opus" } });
  });

  it("--when-idle switches an ended session to the account as it is registered by then (#2961)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const session = showsSession(f, kept);
    const { report } = await waitMinutes(f, 60, () => { f.profile.credentialGeneration = "generation-3"; session.ends(); });
    expect(report).toMatchObject({ ok: true, accountSwitch: { state: "completed" } });
    expect(kept.asks[1].body.targetExecutionProfile).toMatchObject({ credential_generation: "generation-3" });
  });

  it("--when-idle takes the switch back when the account is gone once the session has ended (#2961)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const session = showsSession(f, kept);
    const { report } = await waitMinutes(f, 60, () => { f.profile.referenceId = "another"; session.ends(); });
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "refused", error: { message: expect.stringContaining("work") } } });
    expect(kept.change).toBeUndefined();
    expect(kept.asks.filter(({ body }) => body.targetExecutionProfile?.reference_id === "work")).toHaveLength(1);
    expect(f.runtime.receipt.selectionRevision).toBe(1);
  });

  it("--when-idle looks again when another request replaced the change as the session ended (#2961)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const session = showsSession(f, kept);
    const answer = f.requestBackend.getMockImplementation();
    let raced = false;
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation === "agent_runtime.transition" && r.body.atRest?.replaces && !raced) {
        raced = true;
        kept.change = { ...kept.change, changeId: "from-the-app" };
      }
      return answer(backend, r);
    });
    const { report } = await waitMinutes(f, 60, () => session.ends());
    expect(report).toMatchObject({ ok: true, accountSwitch: { state: "completed" } });
    expect(kept.asks.map(({ body }) => body.atRest.replaces)).toEqual([undefined, "change-1", "from-the-app"]);
  });

  it("--when-idle moves an ended session to a newer registration of the account it runs on (#2961)", async () => {
    const f = accountFixture("claude");
    f.runtime.receipt.executionProfile = { kind: "credential_reference", reference_id: "work", credential_generation: "generation-1" };
    const kept = keepsForRest(f, "agent_background_work");
    const session = showsSession(f, kept);
    const { report } = await waitMinutes(f, 60, () => session.ends());
    expect(report).toMatchObject({ ok: true, accountSwitch: { state: "completed" } });
    expect(kept.asks).toHaveLength(2);
    expect(kept.asks[1].body.targetExecutionProfile).toMatchObject({ reference_id: "work", credential_generation: "generation-2" });
  });

  it("--when-idle starts nothing for a session that ends as the time runs out (#2961)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const session = showsSession(f, kept);
    const { report } = await waitMinutes(f, 5, (waited) => { if (waited >= 5) session.ends(); });
    expect(report.accountSwitch.waited).toMatchObject({ outcome: "timed_out", tries: 1 });
    expect(f.runtime.receipt.selectionRevision).toBe(1);
  });

  it("--when-idle leaves an ended session alone while its restart is under way (#2961)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const session = showsSession(f, kept);
    const answer = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (backend, r) => {
      const got = await answer(backend, r);
      return r.operation === "agent_runtime.projection.inspect" && kept.change
        ? { result: { ...got.result, pendingNativeRehost: { state: "applying", operationId: "restart-1" } } } : got;
    });
    const { report } = await waitMinutes(f, 5, () => session.ends());
    expect(report.accountSwitch.waited).toMatchObject({ outcome: "timed_out", tries: 1 });
  });

  it("--when-idle asks once for a session read as ended that the backend finds at work (#2961)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const session = showsSession(f, kept);
    const { report } = await waitMinutes(f, 5, () => { session.ends(); kept.busy = "agent_working"; });
    expect(report.accountSwitch.waited).toMatchObject({ outcome: "timed_out", tries: 2 });
  });

  it("--when-idle says so when the switch it made for an ended session did not start (#2961)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const answer = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation === "agent_runtime.transition" && r.body.targetExecutionProfile && r.body.atRest?.replaces) {
        throw new BackendTransportError("backend_transport_remote_error",
          { details: { code: "agent_runtime_repair_required", disposition: "terminal" } });
      }
      return answer(backend, r);
    });
    const session = showsSession(f, kept);
    const { report } = await waitMinutes(f, 60, () => session.ends());
    expect(report.accountSwitch).toMatchObject({ state: "exited", waited: { outcome: "answered" },
      error: { remoteCode: "agent_runtime_repair_required" } });
    expect(report.accountSwitch.waited.waitedMs).toBeLessThan(60_000);
  });

  it("--when-idle waits the same way for a Chat session (#3902)", async () => {
    const f = accountFixture("codex", "local", "structured_protocol");
    const kept = keepsForRest(f);
    const clock = fakeClock();
    const pause = async (ms) => { await clock.sleep(ms); kept.rests(); };
    const report = await collectRunsCommand({ ...f, now: clock.now, pause, errorOutput: vi.fn(), environment: {},
      opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(report).toMatchObject({ ok: true, accountSwitch: { state: "completed", waited: { outcome: "answered", tries: 1 } } });
    expect(kept.asks).toHaveLength(1);
    expect(kept.asks[0].body.targetInteractionProfile).toBe("structured_protocol");
  });

  it("--when-idle asks again after an answer that only means look again, each ask a request of its own (#3902)", async () => {
    const f = accountFixture("claude");
    // At rest once it has started.
    keepsForRest(f, null);
    const transitions = busyThenAdmitted(f, ["agent_starting", "agent_starting"]);
    const clock = fakeClock();
    const errorOutput = vi.fn();
    const report = await collectRunsCommand({ ...f, now: clock.now, pause: clock.sleep, errorOutput, environment: {},
      opts: { ...f.opts, confirmRestart: true, whenIdle: true, timeout: "60" } });
    expect(report).toMatchObject({ ok: true, accountSwitch: { state: "completed",
      waited: { outcome: "answered", tries: 3, waitedMs: 2_000 + 5_000, reasonCode: "agent_starting" } } });
    expect(transitions).toHaveLength(3);
    expect(new Set(transitions.map((r) => r.requestId)).size).toBe(3);
    // Each names the time that is left.
    expect(transitions.map((r) => r.body.atRest.withinMs)).toEqual([60_000, 58_000, 53_000]);
    // Said once: the reason did not change.
    expect(errorOutput).toHaveBeenCalledTimes(1);
    expect(errorOutput.mock.calls[0][0]).toContain("agent_runtime_source_busy (agent_starting): The session is still starting.");
  });

  /** A switch backend whose stop keeps the source, for each reason in turn,
   * then admits the switch (#2662). */
  function keptThenAdmitted(f, reasons, more = {}) {
    const request = f.requestBackend.getMockImplementation();
    const transitions = [];
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation !== "agent_runtime.transition") return request(backend, r);
      transitions.push(r);
      const reasonCode = reasons[transitions.length - 1];
      if (reasonCode === undefined) return request(backend, r);
      // As the transport keeps the backend's refusal.
      throw new BackendTransportError("backend_transport_remote_error", { details: remoteRefusalDetails(undefined, {
        code: "agent_runtime_source_retained", message: "kept",
        details: { disposition: "terminal", reasonCode, ...more },
      }) });
    });
    return transitions;
  }

  it("explains a switch whose stop found the Chat session busy as refused, with nothing to replay (#2662)", async () => {
    const f = accountFixture("codex", "local", "structured_protocol");
    keptThenAdmitted(f, ["agent_working"]);
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "refused", execution: "refused",
      error: { remoteCode: "agent_runtime_source_retained", reasonCode: "agent_working" } } });
    const { error, continuation } = report.accountSwitch;
    expect(error.message).toContain("a running turn");
    expect(error.message).toContain("Nothing was stopped or switched.");
    // Its key only repeats this answer, which every command that sends one
    // is told: dure runtime switch and runs move as well.
    expect(error.message).toContain("then make the change again as a new request: repeating this one only repeats this answer.");
    expect(error.message).not.toContain("run the same command again");
    // That request ended; what the report names is a new one.
    expect(continuation.requestId).not.toBe(f.requestBackend.mock.calls.at(-1)[1].requestId);
    expect(continuation.retry).toEqual(continuation.start);
    expect(continuation.start).toContain(continuation.requestId);
    const text = formatRunsCommand(report);
    expect(text).toContain("agent_runtime_source_retained (agent_working): ");
    expect(text).toContain(`Or wait and switch as soon as it is idle: dure runs switch-account ${f.entry.name} --account work --confirm-restart --when-idle`);
    expect(text).not.toContain("The switch may have happened");
    expect(runsCommandExitCode(report)).toBe(2);
  });

  it("--when-idle asks again when a stop that kept nothing found the Chat session busy, each ask a new request (#2662)", async () => {
    const f = accountFixture("codex", "local", "structured_protocol");
    // A backend that keeps a switch refuses only what means look again.
    const transitions = keptThenAdmitted(f, ["agent_observation_changed", "agent_state_unavailable"]);
    const clock = fakeClock();
    const errorOutput = vi.fn();
    const report = await collectRunsCommand({ ...f, now: clock.now, pause: clock.sleep, errorOutput, environment: {},
      opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(report).toMatchObject({ ok: true, accountSwitch: { state: "completed",
      waited: { outcome: "answered", tries: 3 } } });
    expect(transitions).toHaveLength(3);
    expect(new Set(transitions.map((r) => r.requestId)).size).toBe(3);
    for (const r of transitions) expect({ ...r.body, atRest: undefined }).toEqual({ ...transitions[0].body, atRest: undefined });
    expect(report.accountSwitch.continuation.requestId).toBe(transitions.at(-1).requestId);
    expect(errorOutput).toHaveBeenCalledTimes(2);
    expect(errorOutput.mock.calls[1][0]).toContain(
      "agent_runtime_source_retained (agent_state_unavailable): The session has not reported that it is idle.");
  });

  it("names the request that parked the switch after --when-idle renewed it (#2662)", async () => {
    const f = accountFixture("codex", "local", "structured_protocol");
    const transitions = keptThenAdmitted(f, ["agent_observation_changed"]);
    const kept = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation === "agent_runtime.transition" && transitions.length === 1) {
        transitions.push(r);
        throw new BackendTransportError("backend_transport_remote_error",
          { details: { code: "agent_runtime_repair_required", disposition: "terminal" } });
      }
      return kept(backend, r);
    });
    const clock = fakeClock();
    const report = await collectRunsCommand({ ...f, now: clock.now, pause: clock.sleep, errorOutput: vi.fn(),
      environment: {}, opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(report.accountSwitch).toMatchObject({ state: "exited", error: { remoteCode: "agent_runtime_repair_required" } });
    expect(transitions).toHaveLength(2);
    expect(transitions[1].requestId).not.toBe(transitions[0].requestId);
    expect(report.accountSwitch.continuation).toMatchObject({ requestId: transitions[1].requestId,
      resume: expect.any(Array) });
    // What repeats it is the command that waits.
    expect(report.accountSwitch.continuation.retry).toContain("--when-idle");
  });

  it("names why a stop that wasn't busy kept the session, and refuses rather than calling it uncertain (#2662)", async () => {
    const f = accountFixture("codex", "local", "structured_protocol");
    const transitions = keptThenAdmitted(f, ["managed_provider_launch_failed"]);
    const clock = fakeClock();
    const report = await collectRunsCommand({ ...f, now: clock.now, pause: clock.sleep, errorOutput: vi.fn(),
      environment: {}, opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(transitions).toHaveLength(1);
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "refused", execution: "refused",
      error: { remoteCode: "agent_runtime_source_retained", reasonCode: "managed_provider_launch_failed",
        message: "The session could not be stopped safely, so it was kept as it was. Nothing was stopped or changed. " +
          "Make the change again as a new request: repeating this one only repeats this answer." } } });
    const text = formatRunsCommand(report);
    expect(text).toContain("agent_runtime_source_retained (managed_provider_launch_failed): ");
    expect(text).toContain(`Try again: dure runs switch-account ${f.entry.name} --account work --confirm-restart`);
    expect(text).not.toContain("once the session is idle");
    expect(text).not.toContain("The switch may have happened");
  });

  it.each([
    ["hmux_managed_conversation_writer_conflict", "Another session claimed this conversation, and Dure saw no sign " +
      "that it let it go. Only one session may write a conversation at a time."],
  ])("says that another session holds the conversation when %s kept the session (#2880)", async (reasonCode, why) => {
    const f = accountFixture("claude");
    const transitions = keptThenAdmitted(f, [reasonCode]);
    const clock = fakeClock();
    const report = await collectRunsCommand({ ...f, now: clock.now, pause: clock.sleep, errorOutput: vi.fn(),
      environment: {}, opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(transitions).toHaveLength(1);
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "refused", execution: "refused", error: {
      remoteCode: "agent_runtime_source_retained", reasonCode,
      message: `${why} This session was kept running as it was. Nothing was stopped or changed. Once the other ` +
        "session has ended, make the change again as a new request: repeating this one only repeats this answer." } } });
    const text = formatRunsCommand(report);
    expect(text).toContain(`agent_runtime_source_retained (${reasonCode}): ${why}`);
    expect(text).not.toContain("The switch may have happened");
  });

  /** A terminal switch kept because another session holds its conversation,
   * on a backend and Hmux here that say who runs it: the switching Agent's own
   * session and the other `sessions`, each with the Agents bound to it. `error`
   * fails the lookup, and Hmux here does not answer it unless `hmux`. Hmux
   * answers for the conversation the runtime shows, which a refused try moves
   * to `continuedTo` when given (#2880). */
  function keptForWriter(sessions, { error, hmux = true, continuedTo, transport = "local" } = {}) {
    const f = accountFixture("claude", transport);
    const all = { "session-self": [f.entry.agentId], ...sessions };
    f.backend.profile.expected = { capabilities: [CONVERSATION_RESOLVE_CAPABILITY, NATIVE_SESSION_RESOLVE_CAPABILITY] };
    const request = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation === CONVERSATION_RESOLVE_CAPABILITY) {
        if (error) throw error;
        return { result: { schemaVersion: 1, complete: true,
          agents: [...new Set(Object.values(all).flat())].map((agentId) => ({ agentId, session: null, ended: false })) } };
      }
      if (r.operation === NATIVE_SESSION_RESOLVE_CAPABILITY) {
        return { result: { schemaVersion: 1, sessionId: r.body.sessionId, workspaceId: null, complete: true,
          agents: (all[r.body.sessionId] ?? []).map((agentId) => ({ agentId, workspaceId: "workspace-1", bindingGeneration: 1 })) } };
      }
      return request(backend, r);
    });
    const transitions = keptThenAdmitted(f, ["hmux_managed_conversation_writer_conflict"]);
    const shown = () => transitions.length > 0 && continuedTo ? continuedTo : "conversation-1";
    const inspected = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (backend, r) => r.operation === "agent_runtime.projection.inspect"
      ? { result: { ...f.runtime, receipt: { ...f.runtime.receipt, providerConversationRef: shown() } } }
      : inspected(backend, r));
    const run = async (argv) => hmux ? { kind: "success", stdout: JSON.stringify({
      schema: "hmux-conversation-sessions-v1", schemaVersion: 1, complete: true, sessions: Object.keys(all).map((sessionId) =>
        ({ sessionId, workspaceId: "workspace-1", health: "healthy", conversation: argv[4] === shown() ? "this" : "another" })) }) }
      : { kind: "timeout" };
    return { ...f, transitions, command: "hmux", run, opts: { ...f.opts, confirmRestart: true } };
  }

  it("names the one other Agent that runs the conversation when another session's claim kept the session (#2880)", async () => {
    const f = keptForWriter({ "session-lead": ["lead"] });
    const report = await collectRunsCommand(f);
    expect(f.transitions).toHaveLength(1);
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "refused", execution: "refused", runningAgentId: "lead",
      error: { remoteCode: "agent_runtime_source_retained", reasonCode: "hmux_managed_conversation_writer_conflict" } } });
    expect(report.accountSwitch.error.message).toMatch(/^Another session claimed this conversation, .* make the change again as a new request: repeating this one only repeats this answer\. Agent lead runs this conversation now\. Open that Agent, below, to continue the conversation there\.$/);
    const text = formatRunsCommand(report);
    // It runs, so it is opened, on the backend the switch names.
    expect(text).toContain("Open: dure runs open lead --space <space-id>");
    expect(text).toContain(`Try again: dure runs switch-account ${f.entry.name} --account work --confirm-restart`);
  });

  it.each([
    ["only its own session runs it", {}],
    ["two other sessions run it", { "session-lead": ["lead"], "session-worker": ["worker"] }],
    ["one other session with two Agents runs it", { "session-shared": ["lead", "worker"] }],
    ["another session with no Agent runs it", { "session-unbound": [] }],
    ["the lookup fails", { "session-lead": ["lead"] }, { error: new BackendTransportError("backend_transport_unavailable") }],
    ["Hmux here does not answer", { "session-lead": ["lead"] }, { hmux: false }],
  ])("names nobody when %s after another session's claim kept the session (#2880)", async (_label, sessions, options) => {
    const f = keptForWriter(sessions, options);
    const report = await collectRunsCommand(f);
    expect(report.accountSwitch).toMatchObject({ state: "refused", error: { reasonCode: "hmux_managed_conversation_writer_conflict" } });
    expect(report.accountSwitch).not.toHaveProperty("runningAgentId");
    expect(report.accountSwitch.error.message).toMatch(/repeating this one only repeats this answer\.$/);
    expect(formatRunsCommand(report)).not.toContain("dure runs open");
  });

  it("looks for the conversation the session follows after the refusal, which the switch resumed (#2880)", async () => {
    const f = keptForWriter({ "session-lead": ["lead"] }, { continuedTo: "conversation-2" });
    const report = await collectRunsCommand(f);
    expect(report.accountSwitch).toMatchObject({ runningAgentId: "lead" });
    expect(f.requestBackend.mock.calls.find(([, r]) => r.operation === CONVERSATION_RESOLVE_CAPABILITY)[1].body)
      .toMatchObject({ providerConversationRef: "conversation-2" });
  });

  it("names nobody when another change replaced the runtime after the refusal (#2880)", async () => {
    const f = keptForWriter({ "session-lead": ["lead"] });
    const inspected = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (backend, r) => {
      const answer = await inspected(backend, r);
      return r.operation === "agent_runtime.projection.inspect" && f.transitions.length > 0
        ? { result: { ...answer.result, receipt: { ...answer.result.receipt, selectionRevision: 2 } } } : answer;
    });
    const report = await collectRunsCommand(f);
    expect(report.accountSwitch).not.toHaveProperty("runningAgentId");
    expect(operations(f)).not.toContain(CONVERSATION_RESOLVE_CAPABILITY);
  });

  it("looks for no holder on an SSH backend, whose sessions Hmux here can't see (#2880)", async () => {
    const f = keptForWriter({ "session-lead": ["lead"] }, { transport: "ssh" });
    const report = await collectRunsCommand(f);
    expect(report.accountSwitch).toMatchObject({ state: "refused", error: { reasonCode: "hmux_managed_conversation_writer_conflict" } });
    expect(report.accountSwitch).not.toHaveProperty("runningAgentId");
    expect(operations(f)).not.toContain(CONVERSATION_RESOLVE_CAPABILITY);
  });

  it("looks for no holder when a session was kept for another reason (#2880)", async () => {
    const f = keptForWriter({ "session-lead": ["lead"] });
    keptThenAdmitted(f, ["managed_provider_launch_failed"]);
    const report = await collectRunsCommand(f);
    expect(report.accountSwitch).not.toHaveProperty("runningAgentId");
    expect(operations(f)).not.toContain(CONVERSATION_RESOLVE_CAPABILITY);
  });

  // What follows: the same switch once the login is fixed, at once for a
  // login added again, which the switch itself reads anew, and nothing for a
  // Codex session on another account's folder, which neither a Resume nor a
  // stop on its login moves (#2662).
  it.each([
    ["managed_provider_credential_unavailable", "The session's account can't be used on this backend: its folder is " +
      "missing from the accounts in this backend's Dure home, or the account isn't registered here.", "Once that is fixed"],
    ["managed_provider_credential_stale", "The session's account was registered again since the session started, " +
      "so the session no longer runs on the login it names.", "Try again"],
    // Codex's own login fails with the codes a switch's check of the new
    // login names, and an older backend says no more: the session's own.
    ["codex_app_server_credential_unavailable", "The session's provider says nobody is signed in to its account.",
      "Once that is fixed"],
    ["codex_app_server_credential_stale", "The session's provider runs on another account folder than the one " +
      "the session names.", undefined],
  ])("says in words that the session's own login failed when %s kept it (#2662)", async (reasonCode, why, next) => {
    const f = accountFixture("codex", "local", "structured_protocol");
    const transitions = keptThenAdmitted(f, [reasonCode]);
    const clock = fakeClock();
    const report = await collectRunsCommand({ ...f, now: clock.now, pause: clock.sleep, errorOutput: vi.fn(),
      environment: {}, opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(transitions).toHaveLength(1);
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "refused", error: {
      remoteCode: "agent_runtime_source_retained", reasonCode,
      message: `${why} The session was kept as it was, still running on that login. Nothing was stopped or ` +
        "changed. Once that account can be used again, make the change again as a new request: repeating this " +
        "one only repeats this answer." } } });
    const text = formatRunsCommand(report);
    expect(text).toContain(`agent_runtime_source_retained (${reasonCode}): ${why}`);
    const again = `dure runs switch-account ${f.entry.name} --account work --confirm-restart`;
    if (next) expect(text).toContain(`${next}: ${again}`);
    else expect(text).not.toContain(again);
    expect(text).not.toContain("resume");
    if (next !== "Try again") expect(text).not.toContain("Try again");
  });

  // A Codex Chat's switch asks Codex about the login it switches to before it
  // stops anything, and the backend says the codes are that login's (#2662,
  // #2816).
  it.each([
    ["codex_app_server_credential_unavailable", "“work” is signed out where the session runs, so the session " +
      "stays on its current login and nothing was stopped or changed.", "Once “work” is signed in again"],
    ["codex_app_server_credential_stale", "Where the session runs, Codex doesn't use the folder of “work”, so " +
      "nothing was stopped or changed.", undefined],
  ])("names the account it switches to when its login %s kept the session (#2662)", async (reasonCode, why, next) => {
    const f = accountFixture("codex", "local", "structured_protocol");
    const transitions = keptThenAdmitted(f, [reasonCode], { reasonLogin: "target" });
    const clock = fakeClock();
    const report = await collectRunsCommand({ ...f, now: clock.now, pause: clock.sleep, errorOutput: vi.fn(),
      environment: {}, opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(transitions).toHaveLength(1);
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "refused", error: {
      remoteCode: "agent_runtime_source_retained", reasonCode, reasonLogin: "target",
      message: why } } });
    const text = formatRunsCommand(report);
    expect(text).toContain(`agent_runtime_source_retained (${reasonCode}): ${why}`);
    const again = `dure runs switch-account ${f.entry.name} --account work --confirm-restart`;
    if (next) expect(text).toContain(`${next}: ${again}`);
    else expect(text).not.toContain(again);
    expect(text).not.toContain("The session's provider");
    expect(text).not.toContain("Try again");
  });

  it("names a session Dure is still bringing back, and switches once it runs (#2662)", async () => {
    const f = accountFixture("codex", "local", "structured_protocol");
    const transitions = keptThenAdmitted(f, ["managed_provider_recovery_pending"]);
    const clock = fakeClock();
    const report = await collectRunsCommand({ ...f, now: clock.now, pause: clock.sleep, errorOutput: vi.fn(),
      environment: {}, opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    // A recovery isn't a busy reason, so --when-idle doesn't wait it out.
    expect(transitions).toHaveLength(1);
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "refused", error: {
      remoteCode: "agent_runtime_source_retained", reasonCode: "managed_provider_recovery_pending",
      message: "Dure is still bringing this session back, so it was kept as it was. Nothing was stopped or " +
        "changed. Once it runs again, make the change again as a new request: repeating this one only repeats " +
        "this answer." } } });
    const text = formatRunsCommand(report);
    expect(text).toContain("Once Dure has brought the session back: dure runs switch-account " +
      `${f.entry.name} --account work --confirm-restart`);
    expect(text).not.toContain("Try again");
  });

  it("--when-idle prints what it waits on as a JSON line under --json", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f);
    const clock = fakeClock();
    const errorOutput = vi.fn();
    const pause = async (ms) => { await clock.sleep(ms); kept.rests(); };
    const report = await collectRunsCommand({ ...f, now: clock.now, pause, errorOutput, environment: {},
      opts: { ...f.opts, confirmRestart: true, whenIdle: true, json: true } });
    expect(report.accountSwitch.state).toBe("completed");
    expect(errorOutput).toHaveBeenCalledTimes(1);
    expect(JSON.parse(errorOutput.mock.calls[0][0])).toMatchObject({ schemaVersion: 1,
      kind: "dure.runs.switch_account.waiting", agentId: f.entry.agentId, account: "work",
      error: { remoteCode: "agent_runtime_source_busy", reasonCode: "agent_working" } });
  });

  it("--when-idle switches at once, and says nothing about waiting, when the session is already idle", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, null);
    const errorOutput = vi.fn();
    const report = await collectRunsCommand({ ...f, errorOutput, environment: {},
      opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(report.accountSwitch).toMatchObject({ state: "completed", waited: { outcome: "answered", tries: 1 } });
    expect(report.accountSwitch.waited).not.toHaveProperty("reasonCode");
    expect(kept.asks).toHaveLength(1);
    expect(errorOutput).not.toHaveBeenCalled();
    expect(formatRunsCommand(report)).not.toContain("Waited");
  });

  it.each([
    // Looks at 0, 2, 7, 17, 32, 47 and 60 s, the last pause cut to the time left.
    ["runs out of time", "timed_out", 124, "Waited 1m 0s, and the session was still not idle."],
    ["is interrupted while it waits", "interrupted", 130, "Stopped waiting after 2s."],
  ])("--when-idle that %s takes the switch back, so nothing is switched afterwards (#3902)", async (_label, outcome, exitCode, line) => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const clock = fakeClock();
    const aborted = new AbortController();
    // Ctrl-C arrives during the first pause.
    const pause = async (ms) => { await clock.sleep(ms); if (outcome === "interrupted") aborted.abort(); };
    const report = await collectRunsCommand({ ...f, now: clock.now, pause, errorOutput: () => {},
      environment: {}, signal: aborted.signal, opts: { ...f.opts, confirmRestart: true, whenIdle: true, timeout: "60" } });
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "refused", execution: "refused",
      waited: { outcome, tries: 1 },
      error: { remoteCode: "agent_runtime_source_busy", reasonCode: "agent_background_work" } } });
    expect(runsCommandExitCode(report)).toBe(exitCode);
    if (outcome === "timed_out") expect(report.accountSwitch.waited.waitedMs).toBe(60_000);
    // The ask, whose deadline is the timeout, then the one request that
    // removes its change: what the Agent runs on, built on that change.
    expect(kept.asks).toHaveLength(2);
    expect(kept.asks[0].body.atRest).toEqual({ withinMs: 60_000 });
    expect(kept.asks[1].body).toMatchObject({ expectedSourceRevision: 1, targetInteractionProfile: "native_cli",
      atRest: { replaces: "change-1" } });
    expect(kept.asks[1].body).not.toHaveProperty("targetExecutionProfile");
    expect(kept.asks[1].body).not.toHaveProperty("targetLaunchSelection");
    expect(kept.change).toBeUndefined();
    const text = formatRunsCommand(report);
    expect(text).toContain(line);
    expect(text).toContain("run the same command again");
    expect(text).not.toContain("still waits at the backend");
    expect(text).toContain(`Retry once the session is idle: dure runs switch-account ${f.entry.name} --account work --confirm-restart`);
    expect(text).not.toContain("--when-idle");
    expect(report.accountSwitch.continuation.retry).not.toContain("--when-idle");
  });

  it("--when-idle whose read of the runtime fails says that the switch still waits, and how to take it back (#3902)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const request = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation === "agent_runtime.projection.inspect" && kept.asks.length > 0) {
        throw new BackendTransportError("backend_transport_remote_error", { details: { code: "agent_runtime_store_failed" } });
      }
      return request(backend, r);
    });
    const clock = fakeClock();
    const report = await collectRunsCommand({ ...f, now: clock.now, pause: clock.sleep, errorOutput: () => {},
      environment: {}, opts: { ...f.opts, confirmRestart: true, whenIdle: true, timeout: "60" } });
    expect(report.accountSwitch).toMatchObject({ ok: false, state: "refused", execution: "refused",
      waited: { outcome: "answered", tries: 1 }, error: { remoteCode: "agent_runtime_store_failed" } });
    expect(runsCommandExitCode(report)).toBe(2);
    // Nothing more was sent: the runtime could not be read to build it on.
    expect(kept.asks).toHaveLength(1);
    const text = formatRunsCommand(report);
    expect(text).toContain("The switch could not be taken back, so it still waits at the backend, which makes it once " +
      "the session is idle. To see it and take it back: dure runs switch-account ");
    // The preview, which says what waits then: by then the switch may have been made.
    expect(text).toMatch(/--account default --backend local$/m);
    expect(text).toContain("Waiting until the session is idle, at most until 1970-01-01T00:01:00.000Z: account work.");
    expect(report.accountSwitch.atRest).toMatchObject({ changeId: "change-1", deadlineMs: 60_000 });
    expect(text).not.toContain("Try again");
  });

  it("--when-idle sends nothing once Ctrl-C came before it asked", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f);
    const aborted = new AbortController();
    aborted.abort();
    const report = await collectRunsCommand({ ...f, errorOutput: () => {}, environment: {}, signal: aborted.signal,
      opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(operations(f)).not.toContain("agent_runtime.transition");
    expect(kept.asks).toHaveLength(0);
    expect(report.accountSwitch).toMatchObject({ state: "refused", waited: { outcome: "interrupted", tries: 0 },
      error: { code: "account_switch_interrupted" } });
    expect(runsCommandExitCode(report)).toBe(130);
    expect(formatRunsCommand(report)).toContain("Interrupted before the switch was sent.");
  });

  /** A wait whose look at the source finds the backend gone, as an update
   * leaves it (#2881): reads fail with `code` from the first one after the
   * first try until `answers(profile)` says the backend that took over is
   * asked. `resolveBackend` gives the backend in use, then each of
   * `resolves`, then `next`, whose profile names another generation. */
  function replacedWhileWaiting(f, code, answers, resolves = []) {
    const request = f.requestBackend.getMockImplementation();
    const next = { ...f.backend, profile: { ...f.backend.profile, generation: "after-update" } };
    const results = [f.backend, ...resolves];
    const resolveBackend = vi.fn(async () => (results.length ? results.shift() : next));
    f.requestBackend.mockImplementation(async (profile, r) => {
      const waiting = f.requestBackend.mock.calls.some(([, c]) => c.operation === "agent_runtime.transition");
      if (waiting && r.operation !== "agent_runtime.transition" && !answers(profile)) {
        throw new BackendTransportError(code);
      }
      return request(profile, r);
    });
    return { next, resolveBackend };
  }

  it.each([
    ["backend_transport_unavailable", []],
    ["backend_transport_generation_mismatch", []],
    // Resolving it again first finds it still switching, then taking changes.
    ["backend_transport_unavailable", [{ error: new LocalBackendError("recovering") }]],
  ])("--when-idle goes on with the local backend that took over after %s (#2881)", async (code, resolves) => {
      const f = accountFixture("claude");
      const kept = keepsForRest(f);
      const { resolveBackend } = replacedWhileWaiting(f, code, (profile) => profile.generation === "after-update",
        resolves);
      // The backend that took over holds the switch, and makes it.
      const answer = f.requestBackend.getMockImplementation();
      f.requestBackend.mockImplementation(async (profile, r) => {
        if (profile.generation === "after-update" && kept.change) kept.rests();
        return answer(profile, r);
      });
      const clock = fakeClock();
      const errorOutput = vi.fn();
      const report = await collectRunsCommand({ ...f, resolveBackend, now: clock.now, pause: clock.sleep, errorOutput,
        environment: {}, opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
      expect(report).toMatchObject({ ok: true, accountSwitch: { state: "completed", waited: { outcome: "answered", tries: 1 } } });
      // The switch was asked for once, of the backend that was replaced.
      expect(kept.asks).toHaveLength(1);
      expect(f.requestBackend.mock.calls.find(([, r]) => r === kept.asks[0])[0].generation).toBeUndefined();
      // Resolved again as one that takes changes, as often as it took.
      expect(resolveBackend.mock.calls.slice(1)).toEqual(Array(1 + resolves.length).fill([{ takesChanges: true }]));
      const notices = errorOutput.mock.calls.map(([line]) => line).filter((line) => line.includes(code));
      expect(notices).toEqual([expect.stringContaining(`${code}: The backend was replaced or did not answer, as when ` +
        "Dure updates. Nothing was switched; the command goes on with the backend that takes over.")]);
    });

  it("--when-idle that runs out while the backend doesn't answer ends with that and sends nothing more (#2881)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f);
    const { resolveBackend } = replacedWhileWaiting(f, "backend_transport_unavailable", () => false);
    const clock = fakeClock();
    const paused = [];
    const pause = (ms) => { paused.push(ms); return clock.sleep(ms); };
    const errorOutput = vi.fn();
    const report = await collectRunsCommand({ ...f, resolveBackend, now: clock.now, pause, errorOutput,
      environment: {}, opts: { ...f.opts, confirmRestart: true, whenIdle: true, timeout: "60" } });
    expect(kept.asks).toHaveLength(1);
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "refused", execution: "refused",
      waited: { outcome: "timed_out", waitedMs: 60_000, backendUnanswered: true },
      error: { code: "backend_transport_unavailable" } } });
    // It backs off while nothing answers, as between looks.
    expect(paused.slice(0, 5)).toEqual([2_000, 5_000, 10_000, 15_000, 15_000]);
    expect(errorOutput.mock.calls.filter(([line]) => line.includes("backend_transport_unavailable"))).toHaveLength(1);
    const text = formatRunsCommand(report);
    expect(text).toContain("Waited 1m 0s, and Dure's backend did not answer.");
    expect(text).toContain(`Once Dure's backend answers: dure runs switch-account ${f.entry.name} --account work --confirm-restart`);
    expect(text).not.toContain("--when-idle");
    expect(text).not.toContain("still not idle");
    // Its deadline was the timeout, so the change it left is never made.
    expect(text).not.toContain("still waits at the backend");
  });

  it("--when-idle stopped by Ctrl-C while the backend doesn't answer says that the switch still waits (#2881)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f);
    const { resolveBackend } = replacedWhileWaiting(f, "backend_transport_unavailable", () => false);
    const clock = fakeClock();
    const aborted = new AbortController();
    let pauses = 0;
    // Ctrl-C arrives during the second pause, after the backend went away.
    const pause = async (ms) => { await clock.sleep(ms); if (++pauses === 2) aborted.abort(); };
    const report = await collectRunsCommand({ ...f, resolveBackend, now: clock.now, pause, errorOutput: vi.fn(),
      environment: {}, signal: aborted.signal, opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(kept.asks).toHaveLength(1);
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "refused",
      waited: { outcome: "interrupted", backendUnanswered: true }, error: { code: "backend_transport_unavailable" } } });
    expect(runsCommandExitCode(report)).toBe(130);
    expect(formatRunsCommand(report)).toContain("so it still waits at the backend, which makes it once the session is idle.");
    expect(report.accountSwitch.atRest).toMatchObject({ changeId: "change-1" });
  });

  it("--when-idle ends with what resolving the backend found when that can't clear by itself (#2881)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f);
    const { resolveBackend } = replacedWhileWaiting(f, "backend_transport_generation_mismatch", () => false,
      [{ error: new LocalBackendError("cli_older_than_backend") }]);
    const clock = fakeClock();
    const errorOutput = vi.fn();
    const report = await collectRunsCommand({ ...f, resolveBackend, now: clock.now, pause: clock.sleep,
      errorOutput, environment: {}, opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(kept.asks).toHaveLength(1);
    expect(resolveBackend).toHaveBeenCalledTimes(2);
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "refused", waited: { outcome: "answered" },
      error: { code: "cli_older_than_backend" } } });
    expect(report.accountSwitch.waited.backendUnanswered).toBeUndefined();
    // Nothing said it would go on.
    expect(errorOutput.mock.calls.some(([line]) => line.includes("goes on with the backend"))).toBe(false);
    expect(formatRunsCommand(report)).toContain("bundle. The switch could not be taken back, so it still waits at the backend");
  });

  it("--when-idle doesn't take over an SSH backend that runs another generation now (#2881)", async () => {
    const f = accountFixture("claude", "ssh");
    const kept = keepsForRest(f);
    const { resolveBackend } = replacedWhileWaiting(f, "backend_transport_generation_mismatch", () => false);
    const clock = fakeClock();
    const report = await collectRunsCommand({ ...f, resolveBackend, now: clock.now, pause: clock.sleep,
      errorOutput: vi.fn(), environment: {}, opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(kept.asks).toHaveLength(1);
    expect(resolveBackend).toHaveBeenCalledTimes(1);
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "refused",
      error: { code: "backend_transport_generation_mismatch" } } });
  });

  it("--when-idle reads the runtime after an answer that was lost, and waits on the switch it finds there (#3902)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f);
    const answer = f.requestBackend.getMockImplementation();
    let lost = false;
    f.requestBackend.mockImplementation(async (backend, r) => {
      const result = await answer(backend, r);
      if (r.operation === "agent_runtime.transition" && !lost) {
        lost = true;
        throw new BackendTransportError("backend_transport_unavailable");
      }
      return result;
    });
    const clock = fakeClock();
    const errorOutput = vi.fn();
    const pause = async (ms) => { await clock.sleep(ms); kept.rests(); };
    const report = await collectRunsCommand({ ...f, now: clock.now, pause, errorOutput, environment: {},
      opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(report).toMatchObject({ ok: true, accountSwitch: { state: "completed", waited: { outcome: "answered", tries: 1 } } });
    expect(kept.asks).toHaveLength(1);
    expect(errorOutput.mock.calls[0][0]).toContain("The backend's answer was lost. The switch waits there, and this command waits for it.");
  });

  it("--when-idle never asks twice when its answer was lost and the runtime shows no switch (#2881)", async () => {
    const f = accountFixture("claude");
    const answer = f.requestBackend.getMockImplementation();
    const asks = [];
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation !== "agent_runtime.transition") return answer(backend, r);
      asks.push(r);
      throw new BackendTransportError("backend_transport_unavailable");
    });
    const clock = fakeClock();
    const report = await collectRunsCommand({ ...f, now: clock.now, pause: clock.sleep, errorOutput: vi.fn(),
      environment: {}, opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(asks).toHaveLength(1);
    expect(report.accountSwitch).toMatchObject({ state: "unconfirmed", error: { code: "backend_transport_unavailable" } });
    // What repeats it is the command that waits: it reads what waits at the
    // backend and replaces exactly that.
    expect(report.accountSwitch.continuation.retry).toEqual(["runs", "switch-account", f.entry.agentId, "--account", "work",
      "--confirm-restart", "--when-idle", "--timeout", "86400", "--backend", "local", "--json"]);
    const text = formatRunsCommand(report);
    expect(text).toContain("The switch may have happened, or may wait at the backend. This retry reads both, so it never switches twice.");
    expect(text).not.toContain("do not switch by name again");
  });

  it("--when-idle keeps the conversation the session followed while it waited", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const clock = fakeClock();
    let pauses = 0;
    // Claude's /clear: the Host follows its successor. Then the session rests.
    const pause = async (ms) => {
      await clock.sleep(ms);
      f.runtime.receipt = { ...f.runtime.receipt, providerConversationRef: "conversation-2" };
      if (++pauses === 2) kept.rests();
    };
    const report = await collectRunsCommand({ ...f, now: clock.now, pause, errorOutput: () => {}, environment: {},
      opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(kept.asks).toHaveLength(1);
    expect(report).toMatchObject({ ok: true, accountSwitch: { state: "completed", conversationId: "conversation-2" } });
  });

  it.each([
    ["another request replaced its switch with one to another account",
      (kept) => { kept.change = { ...kept.change, changeId: "another", choice: { account: { id: "home" } } }; }],
    ["another request took the account out of what waits",
      (kept) => { kept.change = { ...kept.change, changeId: "another", choice: { model: { id: "opus" } } }; }],
    ["its switch was taken back", (kept) => { kept.change = undefined; }],
  ])("--when-idle stops waiting, sending nothing more, when %s (#3902)", async (_label, change) => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const clock = fakeClock();
    const pause = async (ms) => { await clock.sleep(ms); change(kept); };
    const report = await collectRunsCommand({ ...f, now: clock.now, pause, errorOutput: () => {}, environment: {},
      opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(kept.asks).toHaveLength(1);
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "refused", execution: "refused",
      waited: { outcome: "answered", tries: 1 }, error: { code: "account_switch_source_changed" } } });
    expect(runsCommandExitCode(report)).toBe(2);
    expect(formatRunsCommand(report)).not.toContain("may have happened");
  });

  it.each([
    ["is made", 0],
    ["runs out", 124],
  ])("--when-idle goes on with a change that replaced its own and kept the switch, until it %s (#3902)", async (_label, exitCode) => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const clock = fakeClock();
    let pauses = 0;
    // A model picked in the app replaces the change: it carries the account on, for a day.
    const pause = async (ms) => {
      await clock.sleep(ms);
      pauses += 1;
      if (pauses === 1) {
        kept.change = { ...kept.change, changeId: "from-the-app", deadlineMs: 86_400_000,
          choice: { ...kept.change.choice, model: { id: "opus" } } };
      }
      if (pauses === 3 && exitCode === 0) kept.rests();
    };
    const report = await collectRunsCommand({ ...f, now: clock.now, pause, errorOutput: () => {}, environment: {},
      opts: { ...f.opts, confirmRestart: true, whenIdle: true, timeout: "60" } });
    expect(runsCommandExitCode(report)).toBe(exitCode);
    if (exitCode === 0) {
      expect(report.accountSwitch).toMatchObject({ state: "completed", waited: { outcome: "answered", tries: 1 } });
      expect(kept.asks).toHaveLength(1);
      return;
    }
    // Nothing is switched after the command said it would stop waiting: the
    // switch is taken out of the change that holds it now, whose model waits on.
    expect(report.accountSwitch).toMatchObject({ state: "refused", waited: { outcome: "timed_out", tries: 1 } });
    expect(kept.asks).toHaveLength(2);
    expect(kept.asks[1].body).toMatchObject({ atRest: { replaces: "from-the-app" }, targetLaunchSelection: { model: "opus" } });
    expect(kept.asks[1].body).not.toHaveProperty("targetExecutionProfile");
    expect(formatRunsCommand(report)).not.toContain("still waits");
  });

  it("--when-idle that runs out says that a change which replaced its own still waits, when it can't take the switch back (#3902)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const clock = fakeClock();
    const answer = f.requestBackend.getMockImplementation();
    let replaced = false;
    // Once the app's request replaced the change, the backend refuses the take-back.
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation === "agent_runtime.transition" && replaced) {
        throw new BackendTransportError("backend_transport_remote_error",
          { details: { code: "agent_runtime_transition_conflict", disposition: "terminal" } });
      }
      return answer(backend, r);
    });
    const pause = async (ms) => {
      await clock.sleep(ms);
      if (replaced) return;
      replaced = true;
      kept.change = { ...kept.change, changeId: "from-the-app", deadlineMs: 86_400_000,
        choice: { ...kept.change.choice, model: { id: "opus" } } };
    };
    const report = await collectRunsCommand({ ...f, now: clock.now, pause, errorOutput: () => {}, environment: {},
      opts: { ...f.opts, confirmRestart: true, whenIdle: true, timeout: "60" } });
    // That change's deadline is a day, not the command's minute.
    expect(report.accountSwitch).toMatchObject({ state: "refused", waited: { outcome: "timed_out" },
      atRest: { changeId: "from-the-app", deadlineMs: 86_400_000 } });
    expect(runsCommandExitCode(report)).toBe(124);
    const text = formatRunsCommand(report);
    expect(text).toContain("The switch could not be taken back, so it still waits at the backend");
    expect(text).toContain("at most until 1970-01-02T00:00:00.000Z: account work, model opus.");
  });

  it("--when-idle says nothing more once it was told to end, and still takes its switch back (#3902)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const clock = fakeClock();
    const aborted = new AbortController();
    const answer = f.requestBackend.getMockImplementation();
    // The terminal closes while the first ask is on its way.
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation === "agent_runtime.transition" && kept.asks.length === 0) aborted.abort();
      return answer(backend, r);
    });
    const errorOutput = vi.fn();
    const report = await collectRunsCommand({ ...f, now: clock.now, pause: clock.sleep, errorOutput,
      environment: {}, signal: aborted.signal, opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(errorOutput).not.toHaveBeenCalled();
    expect(kept.asks).toHaveLength(2);
    expect(kept.change).toBeUndefined();
    expect(report.accountSwitch).toMatchObject({ state: "refused", waited: { outcome: "interrupted", tries: 1 } });
    expect(runsCommandExitCode(report)).toBe(130);
  });

  it("--when-idle on the account the Agent runs on asks once, and leaves what else waits for it alone (#3902)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    // A model picked in the app waits, for a day.
    const waits = { changeId: "held-1", askedRevision: 1, choice: { model: { id: "opus" } }, askedAtMs: 0, deadlineMs: 86_400_000 };
    kept.change = waits;
    const report = await collectRunsCommand({ ...f, errorOutput: () => {}, environment: {},
      opts: { ...f.opts, account: "default", confirmRestart: true, whenIdle: true, timeout: "60" } });
    expect(report.accountSwitch).toMatchObject({ ok: true, state: "unchanged" });
    expect(kept.asks).toHaveLength(0);
    expect(kept.change).toEqual(waits);
  });

  it("--when-idle says so when taking its switch back made what else waited, as the Agent rested by then (#3902)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    kept.change = { changeId: "held-1", askedRevision: 1, choice: { model: { id: "opus" } }, askedAtMs: 0, deadlineMs: 90_000 };
    const clock = fakeClock();
    const answer = f.requestBackend.getMockImplementation();
    // The change ended at its deadline, and the Agent rests as the model is asked for again.
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation !== "agent_runtime.transition" || kept.asks.length === 0) return answer(backend, r);
      kept.asks.push(r);
      kept.change = undefined;
      return { result: { schemaVersion: 1, receipt: { ...f.runtime.receipt, selectionRevision: 2, model: "opus" } } };
    });
    const pause = async (ms) => {
      await clock.sleep(ms);
      if (clock.now() >= 60_000 && kept.change) kept.change = { ...kept.change, cause: "deadline_passed" };
    };
    const report = await collectRunsCommand({ ...f, now: clock.now, pause, errorOutput: () => {},
      environment: {}, opts: { ...f.opts, confirmRestart: true, whenIdle: true, timeout: "60" } });
    expect(report.accountSwitch).toMatchObject({ state: "refused", restMade: true, waited: { outcome: "timed_out" } });
    expect(runsCommandExitCode(report)).toBe(124);
    expect(kept.asks[1].body).toMatchObject({ atRest: { replaces: "change-1" }, targetLaunchSelection: { model: "opus" } });
    expect(formatRunsCommand(report)).toContain("What else waited for the Agent was made as the command stopped waiting, " +
      "since its session was idle.");
  });

  it("--when-idle says why the backend ended the switch, and takes the ended change away (#3902)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const clock = fakeClock();
    const pause = async (ms) => {
      await clock.sleep(ms);
      if (kept.change) kept.change = { ...kept.change, cause: "provider_credential_profile_unavailable" };
    };
    const report = await collectRunsCommand({ ...f, now: clock.now, pause, errorOutput: () => {}, environment: {},
      opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "refused", waited: { outcome: "answered" },
      error: { remoteCode: "provider_credential_profile_unavailable" } } });
    expect(runsCommandExitCode(report)).toBe(2);
    expect(formatRunsCommand(report)).toContain("provider_credential_profile_unavailable: The backend could not make the " +
      "switch when the session was idle, so the switch ended.");
    expect(formatRunsCommand(report)).not.toContain("still waits at the backend");
    // Its caller has the cause, so the ended change is replaced by nothing.
    expect(kept.asks).toHaveLength(2);
    expect(kept.asks[1].body.atRest).toEqual({ replaces: "change-1" });
    expect(kept.asks[1].body).not.toHaveProperty("targetExecutionProfile");
    expect(kept.change).toBeUndefined();
  });

  it("--when-idle whose change the backend ended at its deadline ends as a wait that ran out (#3902)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const clock = fakeClock();
    const pause = async (ms) => {
      await clock.sleep(ms);
      if (kept.change) kept.change = { ...kept.change, cause: "deadline_passed" };
    };
    const report = await collectRunsCommand({ ...f, now: clock.now, pause, errorOutput: () => {}, environment: {},
      opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(report).toMatchObject({ ok: false, accountSwitch: { state: "refused", waited: { outcome: "timed_out" },
      error: { remoteCode: "agent_runtime_source_busy" } } });
    expect(runsCommandExitCode(report)).toBe(124);
  });

  it("--when-idle takes the switch back when Ctrl-C comes while it reads the runtime", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const clock = fakeClock();
    const aborted = new AbortController();
    const request = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation === "agent_runtime.projection.inspect" && kept.asks.length > 0) aborted.abort();
      return request(backend, r);
    });
    const report = await collectRunsCommand({ ...f, now: clock.now, pause: clock.sleep, errorOutput: () => {},
      environment: {}, signal: aborted.signal, opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(kept.asks).toHaveLength(2);
    expect(kept.change).toBeUndefined();
    expect(report.accountSwitch).toMatchObject({ state: "refused", waited: { outcome: "interrupted", tries: 1 },
      error: { remoteCode: "agent_runtime_source_busy" } });
    expect(runsCommandExitCode(report)).toBe(130);
  });

  /** The runtime while the backend makes a change to `target`. Its waiting
   * change stays in it until that change commits. */
  const changingTo = (f, target, atRest) => ({ result: { schemaVersion: 1, state: "transitioning", agentId: f.entry.agentId,
    projectionContext: f.runtime.projectionContext, operationId: "operation-2", stage: "source_stopped",
    journalRevision: 1, targetInteractionProfile: "native_cli", targetExecutionProfile: target,
    ...(atRest ? { atRest } : {}) } });

  it.each([
    ["is being made", "waiting", 75, true],
    ["is being made, its change gone already", "waiting", 75, false],
    ["was made", "completed", 0, false],
  ])("--when-idle that gives up as the switch %s reports that, and takes nothing back (#3902)", async (_label, state, exitCode, shown) => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const clock = fakeClock();
    const aborted = new AbortController();
    const answer = f.requestBackend.getMockImplementation();
    let making = false;
    f.requestBackend.mockImplementation(async (backend, r) => r.operation === "agent_runtime.projection.inspect" && making
      ? changingTo(f, kept.target, shown ? kept.change : undefined) : answer(backend, r));
    // The session rests as Ctrl-C arrives, during the first pause.
    const pause = async (ms) => {
      await clock.sleep(ms);
      if (state === "waiting") making = true; else kept.rests();
      aborted.abort();
    };
    const report = await collectRunsCommand({ ...f, now: clock.now, pause, errorOutput: () => {},
      environment: {}, signal: aborted.signal, opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(report.accountSwitch).toMatchObject({ state, waited: { outcome: "answered" } });
    expect(runsCommandExitCode(report)).toBe(exitCode);
    expect(kept.asks).toHaveLength(1);
    if (state === "waiting") {
      expect(report.accountSwitch.error).toMatchObject({ code: "account_switch_under_way" });
      expect(formatRunsCommand(report)).toContain("The switch is under way, and Dure keeps trying on its own.");
    }
  });

  it("--when-idle that can't take its switch back while another change is under way says that it still waits (#3902)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const clock = fakeClock();
    const aborted = new AbortController();
    const answer = f.requestBackend.getMockImplementation();
    let moving = false;
    // Recovery moves the Agent to another account: its runtime takes no request until that is made.
    f.requestBackend.mockImplementation(async (backend, r) => r.operation === "agent_runtime.projection.inspect" && moving
      ? changingTo(f, { ...kept.target, reference_id: "home" }, kept.change) : answer(backend, r));
    const pause = async (ms) => { await clock.sleep(ms); moving = true; aborted.abort(); };
    const report = await collectRunsCommand({ ...f, now: clock.now, pause, errorOutput: () => {},
      environment: {}, signal: aborted.signal, opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(report.accountSwitch).toMatchObject({ state: "refused", waited: { outcome: "interrupted", tries: 1 },
      atRest: { changeId: "change-1" } });
    expect(report.accountSwitch.waited).not.toHaveProperty("backendUnanswered");
    expect(runsCommandExitCode(report)).toBe(130);
    expect(kept.asks).toHaveLength(1);
    const text = formatRunsCommand(report);
    expect(text).toContain("The switch could not be taken back, so it still waits at the backend");
    expect(text).toContain("Waiting until the session is idle, at most until ");
  });

  it("--when-idle whose take-back the backend refuses says that the switch still waits, not that nothing answered (#3902)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const clock = fakeClock();
    const aborted = new AbortController();
    const answer = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation === "agent_runtime.transition" && kept.asks.length > 0) {
        throw new BackendTransportError("backend_transport_remote_error",
          { details: { code: "agent_runtime_transition_conflict", disposition: "terminal" } });
      }
      return answer(backend, r);
    });
    const pause = async (ms) => { await clock.sleep(ms); aborted.abort(); };
    const report = await collectRunsCommand({ ...f, now: clock.now, pause, errorOutput: () => {},
      environment: {}, signal: aborted.signal, opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(report.accountSwitch).toMatchObject({ state: "refused", waited: { outcome: "interrupted" },
      atRest: { changeId: "change-1" }, error: { remoteCode: "agent_runtime_source_busy" } });
    expect(report.accountSwitch.waited).not.toHaveProperty("backendUnanswered");
    expect(runsCommandExitCode(report)).toBe(130);
    const text = formatRunsCommand(report);
    expect(text).toContain("The switch could not be taken back, so it still waits at the backend");
    expect(text).not.toContain("did not answer");
  });

  it("--when-idle says at once that the backend ended the switch, also while the Agent's runtime is changing (#3902)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    const clock = fakeClock();
    const answer = f.requestBackend.getMockImplementation();
    let back = false;
    // Its target did not start, so the backend ended the change and takes the Agent back to what it ran on.
    f.requestBackend.mockImplementation(async (backend, r) => r.operation === "agent_runtime.projection.inspect" && back
      ? changingTo(f, f.runtime.receipt.executionProfile, { ...kept.change, cause: "provider_exited" }) : answer(backend, r));
    const pause = async (ms) => { await clock.sleep(ms); back = true; };
    const report = await collectRunsCommand({ ...f, now: clock.now, pause, errorOutput: () => {}, environment: {},
      opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(report.accountSwitch).toMatchObject({ state: "refused", waited: { outcome: "answered", waitedMs: 2_000 },
      error: { remoteCode: "provider_exited" } });
    expect(runsCommandExitCode(report)).toBe(2);
    expect(kept.asks).toHaveLength(1);
    const text = formatRunsCommand(report);
    expect(text).toContain("so the switch ended. The Agent's runtime is changing now: dure runs show ");
    expect(text).not.toContain("still waits");
  });

  it.each([
    ["before its change's deadline", false],
    ["after its change's deadline", true],
  ])("--when-idle carries on what else waits for the Agent, and takes back only its own switch %s (#3902)", async (_label, ended) => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f, "agent_background_work");
    // A model picked in the app waits already.
    kept.change = { changeId: "held-1", askedRevision: 1, choice: { model: { id: "opus" } }, askedAtMs: 0, deadlineMs: 90_000 };
    const clock = fakeClock();
    // The backend's clock reaches the deadline a moment before or after the command's own.
    const pause = async (ms) => {
      await clock.sleep(ms);
      if (ended && clock.now() >= 60_000) kept.change = { ...kept.change, cause: "deadline_passed" };
    };
    const report = await collectRunsCommand({ ...f, now: clock.now, pause, errorOutput: () => {},
      environment: {}, opts: { ...f.opts, confirmRestart: true, whenIdle: true, timeout: "60" } });
    expect(report.accountSwitch.waited.outcome).toBe("timed_out");
    expect(runsCommandExitCode(report)).toBe(124);
    const [ask, removal] = kept.asks;
    // Built on the change that waits, with its model over what the Agent runs with.
    expect(ask.body).toMatchObject({ atRest: { replaces: "held-1", withinMs: 60_000 },
      targetExecutionProfile: { reference_id: "work" },
      targetLaunchSelection: { model: "opus", permissionMode: f.runtime.receipt.permissionMode } });
    // The model goes on waiting: only the account is taken out.
    expect(removal.body).toMatchObject({ atRest: { replaces: "change-1" }, targetLaunchSelection: { model: "opus" } });
    expect(removal.body).not.toHaveProperty("targetExecutionProfile");
  });

  it("a preview says what waits for the Agent, and that a switch replaces the one that waits (#3902)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f);
    kept.change = { changeId: "held-1", askedRevision: 1, choice: { account: { id: "home" }, model: { id: "opus" } },
      askedAtMs: 0, deadlineMs: 90_000 };
    const preview = await collectRunsCommand({ ...f });
    expect(preview.accountSwitch).toMatchObject({ state: "preview", replaces: "home", atRest: { changeId: "held-1" } });
    const text = formatRunsCommand(preview);
    expect(text).toContain("Waiting until the session is idle, at most until 1970-01-01T00:01:30.000Z: account home, model opus.");
    expect(text).toContain("This replaces the pending switch to home.");
    // One that ended says why, and nothing waits to be replaced.
    kept.change = { ...kept.change, cause: "deadline_passed" };
    const ended = formatRunsCommand(await collectRunsCommand({ ...f }));
    expect(ended).toContain("Ended without being made (deadline_passed): account home, model opus.");
    expect(ended).not.toContain("This replaces");
    expect(kept.asks).toHaveLength(0);
  });

  it("naming the account the Agent runs on takes a waiting switch back, and restarts nothing (#3902)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f);
    const waits = (changeId) => ({ changeId, askedRevision: 1, choice: { account: { id: "work" } }, askedAtMs: 0,
      deadlineMs: 90_000 });
    kept.change = waits("held-1");
    const opts = { ...f.opts, account: "default" };
    const preview = formatRunsCommand(await collectRunsCommand({ ...f, opts }));
    expect(preview).toContain("This cancels the pending switch to work. The Agent stays on default and doesn't restart.");
    expect(preview).toContain("Apply: dure runs switch-account ");
    expect(preview).toContain(" --account default --confirm-restart --backend local");
    expect(kept.asks).toHaveLength(0);
    const applied = await collectRunsCommand({ ...f, opts: { ...opts, confirmRestart: true } });
    expect(applied.accountSwitch).toMatchObject({ state: "unchanged", execution: "completed", cancels: "work" });
    expect(formatRunsCommand(applied)).toContain("Canceled the pending switch to work. The Agent stayed on default without restarting.");
    // One request: what the Agent runs on, built on the change that waited.
    expect(kept.asks).toHaveLength(1);
    expect(kept.asks[0].body).toMatchObject({ expectedSourceRevision: 1, atRest: { replaces: "held-1" } });
    expect(kept.asks[0].body).not.toHaveProperty("targetExecutionProfile");
    expect(kept.change).toBeUndefined();
    // A change another request replaced since the read is not taken back unseen.
    kept.change = waits("held-2");
    const answer = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation === "agent_runtime.transition") kept.change = waits("held-3");
      return answer(backend, r);
    });
    const stale = await collectRunsCommand({ ...f, opts: { ...opts, confirmRestart: true } });
    expect(stale.ok).toBe(false);
    expect(formatRunsCommand(stale)).toContain("The pending switch changed since the preview.");
    expect(kept.change).toEqual(waits("held-3"));
  });

  it("taking a waiting switch back leaves what else waits, and says when the Agent took that at once (#3902)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f);
    const waits = { changeId: "held-1", askedRevision: 1, choice: { account: { id: "work" }, model: { id: "opus" } },
      askedAtMs: 0, deadlineMs: 90_000 };
    kept.change = waits;
    const opts = { ...f.opts, account: "default", confirmRestart: true };
    const applied = await collectRunsCommand({ ...f, opts });
    expect(applied.accountSwitch).toMatchObject({ state: "unchanged", cancels: "work" });
    expect(applied.accountSwitch).not.toHaveProperty("restMade");
    expect(kept.asks[0].body).toMatchObject({ atRest: { replaces: "held-1" },
      targetLaunchSelection: { model: "opus", permissionMode: f.runtime.receipt.permissionMode } });
    expect(kept.asks[0].body).not.toHaveProperty("targetExecutionProfile");
    expect(formatRunsCommand(applied)).toContain("without restarting.");
    // The Agent rests by now: its backend makes the model change at once.
    kept.change = waits;
    const answer = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (backend, r) => r.operation === "agent_runtime.transition"
      ? { result: { schemaVersion: 1, receipt: { ...f.runtime.receipt, selectionRevision: 2, model: "opus" } } }
      : answer(backend, r));
    const made = await collectRunsCommand({ ...f, opts });
    expect(made.accountSwitch).toMatchObject({ state: "unchanged", cancels: "work", restMade: true });
    expect(formatRunsCommand(made)).toContain("Canceled the pending switch to work. The Agent stayed on default, and what " +
      "else waited was made now, as its session was idle.");
  });

  it("drops no model that waits where the backend doesn't say what the Agent runs with (#3902)", async () => {
    const f = accountFixture("claude");
    const kept = keepsForRest(f);
    kept.change = { changeId: "held-1", askedRevision: 1, choice: { account: { id: "work" }, model: { id: "opus" } },
      askedAtMs: 0, deadlineMs: 90_000 };
    const { permissionMode: _mode, ...receipt } = f.runtime.receipt;
    f.runtime.receipt = receipt;
    const back = await collectRunsCommand({ ...f, opts: { ...f.opts, account: "default", confirmRestart: true } });
    expect(back.ok).toBe(false);
    expect(formatRunsCommand(back)).toContain("so the switch can't be taken back without dropping that change. Nothing was changed.");
    kept.change = { ...kept.change, choice: { model: { id: "opus" } } };
    const waited = await collectRunsCommand({ ...f, errorOutput: () => {}, environment: {},
      opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(waited.ok).toBe(false);
    expect(formatRunsCommand(waited)).toContain("so the switch can't keep that change waiting. Nothing was stopped or switched.");
    expect(kept.asks).toHaveLength(0);
  });

  it("--when-idle says that a backend too old to keep a switch needs an update, and sends nothing (#3902)", async () => {
    const f = accountFixture("claude");
    f.backend.profile.expected = { capabilities: [] };
    const report = await collectRunsCommand({ ...f, errorOutput: vi.fn(), environment: {},
      opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(report).toMatchObject({ ok: false, accountSwitch: { error: { code: "backend_transport_profile_capability_missing" } } });
    expect(report.accountSwitch.error.message).toContain("Backend local is too old to keep a switch until the session is idle.");
    expect(report.accountSwitch.error.message).toContain("Nothing was stopped or switched.");
    expect(operations(f)).not.toContain("agent_runtime.transition");
    // Without the wait it switches as before.
    const plain = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(plain.accountSwitch.state).toBe("completed");
  });

  it("looks at once and after each pause, and never once Ctrl-C came", async () => {
    const clock = fakeClock();
    const paused = [];
    const pause = (ms) => { paused.push(ms); return clock.sleep(ms); };
    let looks = 0;
    expect(await lookUntilIdle(async () => (++looks === 6 ? "made" : undefined),
      { timeoutMs: 60_000, now: clock.now, pause })).toEqual({ ended: "made" });
    expect(paused).toEqual([2_000, 5_000, 10_000, 15_000, 15_000]);
    // At 0, 2, 7 and 17 s, and once more when the time is up.
    looks = 0;
    expect(await lookUntilIdle(async () => { looks += 1; }, { timeoutMs: 20_000, now: clock.now, pause: clock.sleep }))
      .toEqual({ gaveUp: "timed_out" });
    expect(looks).toBe(5);
    const aborted = new AbortController();
    aborted.abort();
    const look = vi.fn();
    expect(await lookUntilIdle(look, { timeoutMs: 60_000, signal: aborted.signal })).toEqual({ gaveUp: "interrupted" });
    expect(look).not.toHaveBeenCalled();
  });

  it("--when-idle from inside the Agent's own session schedules the switch and returns at once", async () => {
    const f = accountFixture("claude");
    const source = f.runtime.receipt.authority.authority;
    const clock = fakeClock();
    const deadlineMs = Date.parse("2026-12-28T00:00:00.000Z");
    const request = f.requestBackend.getMockImplementation();
    const waitingChange = {
      changeId: "at-rest-self-1", askedRevision: 1, choice: { account: { id: "work" } },
      askedAtMs: deadlineMs - 60_000, deadlineMs,
    };
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation === "agent_runtime.transition") {
        return { result: { schemaVersion: 1, atRest: waitingChange, reasonCode: "agent_working" } };
      }
      return request(backend, r);
    });
    for (const environment of [
      { HMUX_SESSION_ID: source.binding.sessionId, HMUX_WORKSPACE_ID: source.runtimeWorkspaceId },
      { DURE_AGENT_ID: f.entry.agentId },
    ]) {
      f.requestBackend.mockClear();
      const report = await collectRunsCommand({ ...f, now: clock.now, environment, errorOutput: () => {},
        opts: { ...f.opts, confirmRestart: true, whenIdle: true, timeout: "60" } });
      expect(report).toMatchObject({ ok: true, accountSwitch: {
        ok: true, state: "scheduled", execution: "scheduled", atRest: waitingChange,
        continuation: { cancel: ["runs", "switch-account", f.entry.agentId, "--account", "default",
          "--confirm-restart", "--backend", "local"] },
      } });
      expect(runsCommandExitCode(report)).toBe(0);
      // One transition with atRest, no polling or take-back.
      const transitions = f.requestBackend.mock.calls.filter(([, r]) => r.operation === "agent_runtime.transition");
      expect(transitions).toHaveLength(1);
      expect(transitions[0][1].body.atRest).toEqual({ withinMs: 60_000 });
      // Prints in order: when it happens, until when it waits, and the exact cancel command.
      const text = formatRunsCommand(report);
      const whenIdx = text.indexOf("when this turn ends");
      const untilIdx = text.indexOf("2026-12-28T00:00:00.000Z");
      const cancelIdx = text.indexOf(
        `Take it back: dure runs switch-account ${f.entry.agentId} --account default --confirm-restart --backend local`,
      );
      expect(whenIdx).toBeGreaterThan(-1);
      expect(untilIdx).toBeGreaterThan(whenIdx);
      expect(cancelIdx).toBeGreaterThan(untilIdx);
    }
    // Without --when-idle inside the Agent's own running turn, refusal names --when-idle as the way that works.
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation === "agent_runtime.transition") {
        throw new BackendTransportError("backend_transport_remote_error", { details: {
          code: "agent_runtime_source_busy", disposition: "retry_same", reasonCode: "agent_working" } });
      }
      return request(backend, r);
    });
    const busy = await collectRunsCommand({ ...f, errorOutput: () => {},
      environment: { HMUX_SESSION_ID: source.binding.sessionId, HMUX_WORKSPACE_ID: source.runtimeWorkspaceId },
      opts: { ...f.opts, confirmRestart: true } });
    expect(busy).toMatchObject({ ok: false, accountSwitch: { state: "refused", fromSelf: true } });
    const busyText = formatRunsCommand(busy);
    expect(busyText).toContain(`To schedule this switch for when this turn ends: dure runs switch-account ${f.entry.name} --account work --confirm-restart --when-idle`);
    expect(busyText).not.toContain("Retry once the session is idle");
    // On transport response loss while self-scheduling, unconfirmed uses the backend-waiting retry copy.
    let transitionSent = false;
    f.requestBackend.mockImplementation(async (backend, r) => {
      if (r.operation === "agent_runtime.transition") {
        transitionSent = true;
        throw new BackendTransportError("backend_transport_timeout");
      }
      if (r.operation === "agent_runtime.projection.inspect" && transitionSent) {
        throw new BackendTransportError("backend_transport_timeout");
      }
      return request(backend, r);
    });
    const lost = await collectRunsCommand({ ...f, now: clock.now, errorOutput: () => {},
      environment: { DURE_AGENT_ID: f.entry.agentId },
      opts: { ...f.opts, confirmRestart: true, whenIdle: true, timeout: "60" } });
    expect(lost.accountSwitch).toMatchObject({ ok: false, state: "unconfirmed" });
    expect(formatRunsCommand(lost)).toContain("The switch may have happened, or may wait at the backend.");
    // Another Session's agent still waits as usual (blocking until completed).
    f.requestBackend.mockImplementation(request);
    const other = await collectRunsCommand({ ...f, now: clock.now, pause: clock.sleep, errorOutput: () => {},
      environment: { HMUX_SESSION_ID: "session-another", HMUX_WORKSPACE_ID: source.runtimeWorkspaceId },
      opts: { ...f.opts, confirmRestart: true, whenIdle: true } });
    expect(other.accountSwitch.state).toBe("completed");
  });

  it("takes --when-idle only on a switch-account Apply, and --timeout only beside it", async () => {
    expect(parseRunsOptions(["switch-account", "worker", "--account", "work", "--confirm-restart", "--when-idle",
      "--timeout", "600"])).toMatchObject({ whenIdle: true, timeout: "600", confirmRestart: true });
    const f = accountFixture();
    for (const opts of [
      { ...f.opts, whenIdle: true },
      { ...f.opts, confirmRestart: true, timeout: "60" },
      ...["0", "86401", "1.5", "-1", "soon"].map((timeout) => ({ ...f.opts, confirmRestart: true, whenIdle: true, timeout })),
      { rest: ["resume", f.entry.name], confirmRestart: true, whenIdle: true },
      { rest: ["resume"], conversation: "conversation-1", provider: "claude", whenIdle: true },
    ]) {
      expect(await collectRunsCommand({ ...f, opts })).toMatchObject({ ok: false, error: { code: "runs_request_invalid" } });
    }
    expect(f.requestBackend).not.toHaveBeenCalled();
  });

  it("parses account selection only for switch-account", async () => {
    expect(parseRunsOptions(["switch-account", "worker", "--account", "work", "--confirm-restart"]))
      .toMatchObject({ rest: ["switch-account", "worker"], account: "work", confirmRestart: true });
    const f = accountFixture();
    for (const opts of [{ rest: ["switch-account", f.entry.name] }, { rest: ["show", f.entry.name], account: "work" }]) {
      expect((await collectRunsCommand({ ...f, opts })).ok).toBe(false);
    }
    expect(f.requestBackend).not.toHaveBeenCalled();
  });
});


/** The backend's projection of an agent a committed move put in another project. */
const movedToDestination = (f, sourceMove) => Object.assign(f.runtime.projectionContext, {
  agent: { ...f.runtime.projectionContext.agent, workspaceId: "move-workspace" },
  workspace: { workspaceId: "move-workspace", projectId: "destination", rootPath: "/destination" },
  project: { projectId: "destination", rootPath: "/destination" },
  workspaceMove: { operationId: "move-operation", committedSelectionRevision: 2, sourceRootPath: "/repo", ...sourceMove },
});

it("opens a committed moved Run at its authoritative destination while retaining spawn provenance", () => {
  const f = fixture();
  const original = structuredClone(f.receipt);
  const sourceAuthority = structuredClone(f.runtime.receipt.authority.authority);
  sourceAuthority.binding.providerConversationId = "same-conversation";
  Object.assign(f.runtime.receipt, { selectionRevision: 2, launchIdempotencyKey: "move-launch", providerConversationRef: "same-conversation" });
  const authority = f.runtime.receipt.authority.authority;
  authority.runtimeWorkspaceId = "move-workspace";
  authority.binding.sessionId = "move-session";
  movedToDestination(f, { sourceAuthority });
  const projected = currentRunPresentationPlan({ receipt: f.receipt }, f.runtime);
  expect(projected.plan).toMatchObject({ workspaceId: "move-workspace", authority: { projectId: "destination" } });
  expect(projected.runtimeGeneration.sessionId).toBe("move-session");
  expect(projected.workspace).toEqual({ kind: "project_root" });
  expect(f.receipt).toEqual(original);
  delete f.runtime.projectionContext.workspaceMove;
  expect(() => currentRunPresentationPlan({ receipt: f.receipt }, f.runtime)).toThrow();
});

it("opens a Chat moved to another project (#2905)", () => {
  const chat = fixture();
  chat.receipt = succeededStructuredReceipt();
  const { plan } = chat.receipt;
  const binding = { ...chat.receipt.completed.find((stage) => stage.stage === "structured_launch").evidence.binding,
    providerConversationRef: "moved-conversation" };
  Object.assign(chat.runtime.receipt, { agentId: plan.agentId, providerId: plan.request.providerId, selectionRevision: 2,
    providerConversationRef: "moved-conversation", authority: { interactionProfile: "structured_protocol", binding } });
  chat.runtime.projectionContext.agent = { ...chat.runtime.projectionContext.agent, agentId: plan.agentId,
    providerId: plan.request.providerId };
  movedToDestination(chat, { sourceStructuredBinding: binding });
  expect(currentRunPresentationPlan({ receipt: chat.receipt }, chat.runtime)).toMatchObject({
    interactionProfile: "structured_protocol", plan: { workspaceId: "move-workspace", authority: { projectId: "destination" } },
    binding: { interactionSessionId: binding.interactionSessionId } });
  // A move whose source is another agent is refused, Chat or terminal.
  movedToDestination(chat, { sourceStructuredBinding: { ...binding, agentId: "agent-other" } });
  expect(() => currentRunPresentationPlan({ receipt: chat.receipt }, chat.runtime)).toThrow(/project move/u);
  const terminal = fixture();
  const sourceAuthority = structuredClone(terminal.runtime.receipt.authority.authority);
  Object.assign(sourceAuthority.binding, { agentId: "agent-other", providerConversationId: "conversation-1" });
  movedToDestination(terminal, { sourceAuthority });
  expect(() => currentRunPresentationPlan({ receipt: terminal.receipt }, terminal.runtime)).toThrow(/project move/u);
});

it("opens a moved agent whose conversation changed after the move (#2905)", () => {
  // A conversation the agent began after the move (a cleared Claude session) is still this agent.
  const terminal = fixture();
  const sourceAuthority = structuredClone(terminal.runtime.receipt.authority.authority);
  sourceAuthority.binding.providerConversationId = "conversation-at-move";
  Object.assign(terminal.runtime.receipt, { selectionRevision: 3, launchIdempotencyKey: "move-launch",
    providerConversationRef: "conversation-after-clear" });
  Object.assign(terminal.runtime.receipt.authority.authority, { runtimeWorkspaceId: "move-workspace" });
  terminal.runtime.receipt.authority.authority.binding.sessionId = "move-session";
  movedToDestination(terminal, { sourceAuthority });
  expect(currentRunPresentationPlan({ receipt: terminal.receipt }, terminal.runtime)).toMatchObject({
    plan: { workspaceId: "move-workspace" }, providerConversationRef: "conversation-after-clear" });
});

describe("Agents without a Run record", () => {
  // An app-launched or resumed Agent has a durable backend Agent, a pane and a
  // native runtime, but no spawn receipt. The client projection names it.
  function appAgentFixture({ registryState = "available", observation } = {}) {
    const f = fixture();
    const agentId = "agent-app-resumed";
    const sessionId = "runtime-native-app-1";
    const projectId = "hmux-project:proj-app";
    f.page.runs = [];
    f.runtime.receipt.agentId = agentId;
    f.runtime.receipt.providerId = "claude";
    f.runtime.receipt.selectionRevision = 7;
    f.runtime.receipt.providerConversationRef = "conversation-7";
    f.runtime.receipt.authority.authority.binding.agentId = agentId;
    f.runtime.receipt.authority.authority.binding.sessionId = sessionId;
    f.runtime.projectionContext = { schemaVersion: 1, identity: { kind: "checkpoint_bootstrap", runtimeWorkspaceId: "proj-app" },
      agent: { agentId, providerId: "claude", workspaceId: `agent-workspace:${agentId}` },
      workspace: { workspaceId: `agent-workspace:${agentId}`, projectId, rootPath: "/repo" },
      project: { projectId, rootPath: "/repo" } };
    const registry = { state: registryState, agents: registryState === "available" ? [
      { id: agentId, name: "worker-resumed", displayName: "worker-resumed", project: "project-a", provider: "claude", sessionId },
    ] : [] };
    const profile = { schemaVersion: 1, providerId: "claude", referenceId: "work", credentialGeneration: "generation-2" };
    const current = () => observation ?? f.runtime;
    f.requestBackend.mockImplementation(async (_backend, request) => {
      if (request.operation === "agent_spawn.list") return { result: f.page };
      if (request.operation === "agent_runtime.projection.inspect") {
        return { result: request.body.agentId === agentId ? current()
          : { schemaVersion: 1, state: "unmanaged", agentId: request.body.agentId } };
      }
      if (request.operation === "provider_recovery.get") return { result: { schemaVersion: 1, profiles: [profile], policy: null } };
      if (request.operation === "agent_runtime.transition") return { result: { schemaVersion: 1, receipt: {
        ...f.runtime.receipt, selectionRevision: 8,
        authority: { ...f.runtime.receipt.authority, interactionProfile: request.body.targetInteractionProfile },
        executionProfile: request.body.targetExecutionProfile ?? f.runtime.receipt.executionProfile,
      } } };
      throw new Error(`Unexpected operation ${request.operation}`);
    });
    return { ...f, agentId, sessionId, projectId, registry, loadRegistry: () => registry };
  }

  it.each(["agentId", "sessionId", "name"])("shows an app-resumed Agent selected by its %s", async (key) => {
    const f = appAgentFixture();
    const selector = { agentId: f.agentId, sessionId: f.sessionId, name: "worker-resumed" }[key];
    const report = await collectRunsCommand({ ...f, opts: { rest: ["show", selector] } });
    expect(report).toMatchObject({ ok: true, agent: { agentId: f.agentId, name: "worker-resumed",
      providerId: "claude", projectId: f.projectId }, runtime: f.runtime });
    expect(report.run).toBeUndefined();
    expect(operations(f)).toEqual([...(key === "name" ? NAME_CHECK : []), "agent_spawn.list", "agent_runtime.projection.inspect"]);
    const text = formatRunsCommand(report);
    expect(text).toContain("worker-resumed: stable runtime selection");
    expect(text).toContain("No Run record");
    expect(text).toContain("dure runs switch-account worker-resumed --account <account>");
    expect(text).not.toContain("Operation:");
  });

  it("switches an app-resumed Agent's account through the UI's backend transition", async () => {
    const f = appAgentFixture();
    const preview = await collectRunsCommand({ ...f, opts: { rest: ["switch-account", "worker-resumed"], account: "work" } });
    expect(preview).toMatchObject({ ok: true, agent: { agentId: f.agentId }, accountSwitch: {
      state: "preview", agentId: f.agentId, conversationId: "conversation-7", execution: "not_requested" } });
    const c = preview.accountSwitch.continuation;
    expect(c.start).toEqual(["runtime", "switch", f.agentId, "terminal", "--account", "work",
      "--credential-generation", "generation-2", "--expected-revision", "7", "--idempotency-key", c.requestId,
      "--backend", "local", "--json"]);
    expect(operations(f)).toEqual([...NAME_CHECK, ...switchReads()]);

    f.requestBackend.mockClear();
    const applied = await collectRunsCommand({ ...f, opts: { rest: ["switch-account", f.sessionId], account: "work", confirmRestart: true } });
    expect(applied).toMatchObject({ ok: true, accountSwitch: { state: "completed", execution: "completed" } });
    expect(f.requestBackend.mock.calls.at(-1)[1]).toEqual({ requestId: applied.accountSwitch.continuation.requestId,
      operation: "agent_runtime.transition", requiredCapabilities: ["agent_runtime.transition"],
      body: { schemaVersion: 1, agentId: f.agentId, targetInteractionProfile: "native_cli", expectedSourceRevision: 7,
        targetExecutionProfile: { kind: "credential_reference", reference_id: "work", credential_generation: "generation-2" } } });
  });

  it("resolves an exact Agent ID through the backend when the client projection is unavailable", async () => {
    const f = appAgentFixture({ registryState: "absent" });
    const report = await collectRunsCommand({ ...f, opts: { rest: ["show", f.agentId] } });
    expect(report).toMatchObject({ ok: true, agent: { agentId: f.agentId, name: null, providerId: "claude" } });
    const missing = await collectRunsCommand({ ...f, opts: { rest: ["show", "worker-resumed"] } });
    expect(missing).toMatchObject({ ok: false, error: { code: "run_not_found" } });
    expect(missing.error.message).toContain("name projection is unavailable");
  });

  it("does not treat an Agent ID the backend does not manage as a target", async () => {
    const f = appAgentFixture();
    const report = await collectRunsCommand({ ...f, opts: { rest: ["switch-account", "agent-elsewhere"], account: "work" } });
    expect(report).toMatchObject({ ok: false, error: { code: "run_not_found" } });
    expect(report.error.message).toContain("no managed runtime and no Run record on backend local");
    // Switch and resume read it once more before refusing (#2921); nothing else does.
    expect(operations(f)).toEqual(["agent_spawn.list", "agent_runtime.projection.inspect",
      "agent_runtime.projection.inspect"]);
    f.requestBackend.mockClear();
    const shown = await collectRunsCommand({ ...f, opts: { rest: ["show", "agent-elsewhere"] } });
    expect(shown).toMatchObject({ ok: false, error: { code: "run_not_found" } });
    expect(operations(f)).toEqual(["agent_spawn.list", "agent_runtime.projection.inspect"]);
  });

  it.each([["switch-account", { account: "work" }], ["resume", {}]])(
    "%s goes on with an Agent without a Run record whose runtime the backend recorded after its selection read it",
    async (action, options) => {
      const f = appAgentFixture();
      const answer = f.requestBackend.getMockImplementation();
      let reads = 0;
      f.requestBackend.mockImplementation(async (backend, request) => request.operation === "agent_runtime.projection.inspect" &&
        reads++ === 0 ? { result: { schemaVersion: 1, state: "unmanaged", agentId: f.agentId } } : answer(backend, request));
      const report = await collectRunsCommand({ ...f, run: vi.fn(),
        opts: { rest: [action, "worker-resumed"], ...options } });
      expect(report).toMatchObject({ ok: true, agent: { agentId: f.agentId, name: "worker-resumed", providerId: "claude",
        projectId: f.projectId } });
      expect(report.accountSwitch?.conversationId ?? report.recovery.observation.receipt.providerConversationRef)
        .toBe("conversation-7");
      expect(operations(f).slice(0, 4)).toEqual([...NAME_CHECK, "agent_spawn.list", "agent_runtime.projection.inspect",
        "agent_runtime.projection.inspect"]);
      expect(operations(f).filter((operation) => operation === "agent_runtime.projection.inspect")).toHaveLength(2);
    });

  it.each([["switch-account", { account: "work" }], ["resume", {}]])(
    "%s acts on the runtime the selection read for an Agent without a Run record, without reading it again",
    async (action, options) => {
      const f = appAgentFixture();
      const report = await collectRunsCommand({ ...f, run: vi.fn(), opts: { rest: [action, "worker-resumed"], ...options } });
      expect(report).toMatchObject({ ok: true, agent: { agentId: f.agentId } });
      expect(operations(f).filter((operation) => operation === "agent_runtime.projection.inspect")).toHaveLength(1);
    });

  it.each([["switch-account", { account: "work" }], ["resume", {}]])(
    "%s keeps the selection's refusal of an Agent without a Run record that still has no runtime", async (action, options) => {
      const f = appAgentFixture({ observation: { schemaVersion: 1, state: "unmanaged", agentId: "agent-app-resumed" } });
      const report = await collectRunsCommand({ ...f, opts: { rest: [action, "worker-resumed"], ...options, confirmRestart: true } });
      expect(report).toMatchObject({ ok: false, error: { code: "run_not_found", agentId: f.agentId } });
      expect(report.error.message).toContain("has no managed runtime and no Run record on backend local. " +
        "Select the backend that runs it with --backend.");
      expect(operations(f)).toEqual([...NAME_CHECK, "agent_spawn.list", "agent_runtime.projection.inspect",
        "agent_runtime.projection.inspect"]);
    });

  it("lists every same-named app Agent with its state and an exact retry command, without mutation", async () => {
    const f = appAgentFixture();
    f.registry.agents.push({ id: "agent-app-other", name: "worker-resumed", displayName: "worker-resumed",
      project: "dure", provider: "claude", sessionId: "session-other" });
    const report = await collectRunsCommand({ ...f, opts: { rest: ["switch-account", "worker-resumed"], account: "work", confirmRestart: true } });
    expect(report).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous", candidates: [
      { agentId: f.agentId, name: "worker-resumed", project: "project-a", state: "stable",
        retry: ["runs", "switch-account", f.agentId, "--account", "work", "--backend", "local"] },
      { agentId: "agent-app-other", name: "worker-resumed", project: "dure", state: "unmanaged",
        retry: ["runs", "switch-account", "agent-app-other", "--account", "work", "--backend", "local"] },
    ] } });
    expect(operations(f)).not.toContain("agent_runtime.transition");
    const text = formatRunsCommand(report);
    expect(text.split("\n").slice(1)).toEqual([
      "  worker-resumed\tproject-a\tstable",
      "    dure runs switch-account project-a/worker-resumed --account work --backend local",
      "  worker-resumed\tdure\tunmanaged",
      "    dure runs switch-account dure/worker-resumed --account work --backend local",
    ]);
  });

  const openTarget = async () => ({ state: "requested", spaceId: "space-1", windowLabel: "main" });
  const appWith = (...capabilities) => ({ capabilities });

  it.each([[undefined], [appWith("agent.run_background_v1")]])(
    "keeps refusing to open an Agent without a Run record when the app lacks the contract (%j)", async (descriptor) => {
      const f = appAgentFixture();
      const presentRuntime = vi.fn();
      const report = await collectRunsCommand({ ...f, opts: { rest: ["open", f.agentId], space: "space-1" },
        resolveTarget: openTarget, descriptor, presentRuntime });
      expect(report).toMatchObject({ ok: false, agent: { agentId: f.agentId }, error: { code: "run_record_required" } });
      expect(report.error.message).toContain("Update the app");
      expect(presentRuntime).not.toHaveBeenCalled();
      expect(operations(f)).toEqual(["agent_spawn.list", "agent_runtime.projection.inspect"]);
    });

  it("opens an app-launched Agent's live runtime through an app with the contract, without a launch", async () => {
    const f = appAgentFixture();
    const presentRuntime = vi.fn(async () => ({ state: "opened", pane: { spaceId: "space-1", panelId: "panel-9" } }));
    const descriptor = appWith(AGENT_RUNTIME_PRESENTATION_CAPABILITY);
    const report = await collectRunsCommand({ ...f, opts: { rest: ["open", "worker-resumed"], space: "space-1" },
      resolveTarget: openTarget, descriptor: () => descriptor, presentRuntime });
    expect(report).toMatchObject({ ok: true, agent: { agentId: f.agentId, name: "worker-resumed" },
      presentation: { state: "opened" } });
    expect(presentRuntime).toHaveBeenCalledWith({ agent: report.agent, currentRuntime: f.runtime,
      target: await openTarget(), profile: f.backend.profile, descriptor });
    // No spawn receipt read, no runtime transition, no provider launch.
    expect(operations(f)).toEqual([...NAME_CHECK, "agent_spawn.list", "agent_runtime.projection.inspect"]);
    expect(formatRunsCommand(report)).toBe("worker-resumed: opened space-1/panel-9");
  });

  it("builds the receipt-free request from the backend runtime alone and verifies the pane receipt", async () => {
    const f = appAgentFixture({ registryState: "absent" });
    const fetchImpl = vi.fn(async (_url, init) => {
      const body = JSON.parse(init.body);
      return new Response(JSON.stringify({ ok: true, pane: { spaceId: "space-1", panelId: "panel-9",
        agentId: body.agentId, sessionId: body.sessionId, workspaceId: body.workspaceId,
        runtime: "hmux_managed_v1", outcome: "created" } }), { status: 200 });
    });
    const descriptor = { schemaVersion: 1, apiVersion: 1, port: 6767, token: "token",
      packageVersion: "0.2.62", buildId: "0.2.62+test", channel: "stable", generation: "generation-1",
      processId: 42, startedAtUnixMs: 1, capabilities: [AGENT_RUNTIME_PRESENTATION_CAPABILITY] };
    const report = await collectRunsCommand({ ...f, opts: { rest: ["open", f.agentId], space: "space-1" },
      resolveTarget: openTarget, descriptor,
      presentRuntime: (options) => presentAgentRuntime({ ...options, fetchImpl }) });
    expect(report).toMatchObject({ ok: true, presentation: { state: "opened",
      pane: { panelId: "panel-9", sessionId: f.sessionId, outcome: "created" } } });
    const [url, init] = fetchImpl.mock.calls[0];
    expect(url).toContain("/hmux/attach");
    const source = f.runtime.receipt.authority.authority;
    expect(JSON.parse(init.body)).toEqual({
      schemaVersion: 1, runtime: "hmux_managed_v1", identity: "agent_runtime", source: "local", hostId: "local",
      backendProfileId: "local", agentId: f.agentId, agentName: f.agentId, projectId: f.projectId,
      projectPath: "/repo", providerId: "claude", executionProfile: f.runtime.receipt.executionProfile,
      providerConversationRef: "conversation-7", sessionId: f.sessionId, workspaceId: source.runtimeWorkspaceId,
      workspaceRootPath: "/repo", generation: { runnerPrincipal: source.runnerPrincipal,
        runnerInstance: source.runnerInstance, channelEpoch: source.channelEpoch,
        hostInstanceId: source.hostInstanceId, terminalEpoch: source.terminalEpoch },
      permissionMode: f.runtime.receipt.permissionMode, spaceId: "space-1", windowLabel: "main",
    });
  });

  // After the app lost its state, its Agent list no longer names the Session,
  // but the backend binding still does.
  function lostAppStateFixture({ owners, capability = true, lookupError } = {}) {
    const f = appAgentFixture();
    f.registry.agents = [];
    if (capability) f.backend.profile.expected = { capabilities: [NATIVE_SESSION_RESOLVE_CAPABILITY] };
    const inspect = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, request) => {
      if (request.operation !== NATIVE_SESSION_RESOLVE_CAPABILITY) return inspect(profile, request);
      if (lookupError) throw lookupError;
      return { result: { schemaVersion: 1, sessionId: request.body.sessionId, workspaceId: null, complete: true,
        agents: request.body.sessionId === f.sessionId
          ? (owners ?? [f.agentId]).map((agentId) => ({ agentId, workspaceId: "proj-app", bindingGeneration: 3 }))
          : [] } };
    });
    return f;
  }

  it("reattaches a live Session by its Session ID after the app lost its Agent list, without a launch", async () => {
    const f = lostAppStateFixture();
    const presentRuntime = vi.fn(async () => ({ state: "opened", pane: { spaceId: "space-1", panelId: "panel-9" } }));
    const descriptor = appWith(AGENT_RUNTIME_PRESENTATION_CAPABILITY);
    const report = await collectRunsCommand({ ...f, opts: { rest: ["open", f.sessionId], space: "space-1" },
      resolveTarget: openTarget, descriptor, presentRuntime });
    expect(report).toMatchObject({ ok: true, agent: { agentId: f.agentId, name: null, providerId: "claude",
      projectId: f.projectId }, presentation: { state: "opened" } });
    expect(presentRuntime).toHaveBeenCalledWith({ agent: report.agent, currentRuntime: f.runtime,
      target: await openTarget(), profile: f.backend.profile, descriptor });
    // One read-only lookup; no spawn receipt, transition or provider launch.
    expect(operations(f)).toEqual(["agent_spawn.list", "agent_runtime.projection.inspect",
      NATIVE_SESSION_RESOLVE_CAPABILITY, "agent_runtime.projection.inspect"]);
    expect(f.requestBackend.mock.calls[2][1]).toMatchObject({ operation: NATIVE_SESSION_RESOLVE_CAPABILITY,
      requiredCapabilities: [NATIVE_SESSION_RESOLVE_CAPABILITY], body: { schemaVersion: 1, sessionId: f.sessionId } });
    expect(f.requestBackend.mock.calls.map((call) => call[1].body.agentId).filter(Boolean))
      .toEqual([f.sessionId, f.agentId]);

    const shown = await collectRunsCommand({ ...f, opts: { rest: ["show", f.sessionId] } });
    expect(shown).toMatchObject({ ok: true, agent: { agentId: f.agentId }, runtime: f.runtime });
  });

  it("resolves an exact Agent ID first, without the Session lookup", async () => {
    const f = lostAppStateFixture();
    const report = await collectRunsCommand({ ...f, opts: { rest: ["show", f.agentId] } });
    expect(report).toMatchObject({ ok: true, agent: { agentId: f.agentId } });
    expect(operations(f)).toEqual(["agent_spawn.list", "agent_runtime.projection.inspect"]);
  });

  it.each([
    ["the profile does not declare the lookup", { capability: false }],
    ["the running backend predates the lookup",
      { lookupError: new BackendTransportError("backend_transport_capability_missing") }],
  ])("keeps resolving Agent IDs only when %s", async (_case, options) => {
    const f = lostAppStateFixture(options);
    const report = await collectRunsCommand({ ...f, opts: { rest: ["show", f.sessionId] } });
    expect(report).toMatchObject({ ok: false, error: { code: "run_not_found" } });
    expect(report.error.message).toContain(`Agent ${f.sessionId} has no managed runtime`);
  });

  it("refuses a Session no Agent is bound to, and points to the live Session list", async () => {
    const f = lostAppStateFixture();
    const report = await collectRunsCommand({ ...f, opts: { rest: ["open", "session-unbound"], space: "space-1" },
      resolveTarget: openTarget, descriptor: appWith(AGENT_RUNTIME_PRESENTATION_CAPABILITY), presentRuntime: vi.fn() });
    expect(report).toMatchObject({ ok: false, error: { code: "run_not_found" } });
    expect(report.error.message).toContain("bound Session on backend local matches session-unbound");
    expect(report.error.message).toContain("dure ls --alive");
  });

  it("lists every Agent bound to one Session with an exact retry command, without opening it", async () => {
    const f = lostAppStateFixture({ owners: ["agent-app-resumed", "agent-app-duplicate"] });
    const presentRuntime = vi.fn();
    const report = await collectRunsCommand({ ...f, opts: { rest: ["open", f.sessionId], space: "space-1" },
      resolveTarget: openTarget, descriptor: appWith(AGENT_RUNTIME_PRESENTATION_CAPABILITY), presentRuntime });
    expect(report).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous", candidates: [
      { agentId: f.agentId, state: "stable", retry: ["runs", "open", f.agentId, "--space", "space-1", "--backend", "local"] },
      { agentId: "agent-app-duplicate", state: "unmanaged",
        retry: ["runs", "open", "agent-app-duplicate", "--space", "space-1", "--backend", "local"] },
    ] } });
    expect(report.error.message).toContain(`2 Agents are bound to Session ${f.sessionId}`);
    expect(presentRuntime).not.toHaveBeenCalled();
  });

  it("refuses a malformed Session lookup instead of guessing an Agent", async () => {
    const f = lostAppStateFixture();
    const inspect = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, request) => request.operation === NATIVE_SESSION_RESOLVE_CAPABILITY
      ? { result: { schemaVersion: 1, sessionId: "another-session", complete: true, agents: [] } }
      : inspect(profile, request));
    const report = await collectRunsCommand({ ...f, opts: { rest: ["show", f.sessionId] } });
    expect(report).toMatchObject({ ok: false, error: { code: "runs_response_invalid" } });
  });

  it("refuses a Chat Agent without a Run record before contacting the app", async () => {
    const f = appAgentFixture();
    f.runtime.receipt.authority = { interactionProfile: "structured_protocol",
      binding: { agentId: f.agentId, providerId: "claude", interactionSessionId: "interaction-1" } };
    const fetchImpl = vi.fn();
    const report = await collectRunsCommand({ ...f, opts: { rest: ["open", f.agentId], space: "space-1" },
      resolveTarget: openTarget, descriptor: appWith(AGENT_RUNTIME_PRESENTATION_CAPABILITY),
      presentRuntime: (options) => presentAgentRuntime({ ...options, fetchImpl }) });
    expect(report).toMatchObject({ ok: false, error: { code: "agent_runtime_presentation_unsupported" } });
    expect(fetchImpl).not.toHaveBeenCalled();
  });

  it("names the app SSH Host of a remote Agent's backend to an app that reads it", () => {
    const f = appAgentFixture();
    const request = agentRuntimePresentationRequest({ agent: { agentId: f.agentId, name: null }, currentRuntime: f.runtime,
      target: { state: "requested", spaceId: "s", windowLabel: "main" },
      profile: { id: "build", transport: { kind: "ssh", host: "build.example.test", port: 22, user: "dure" } },
      descriptor: { capabilities: [RUN_BACKGROUND_CAPABILITY],
        capabilityFeatures: { [RUN_BACKGROUND_CAPABILITY]: [APP_HOST_TARGET_FEATURE] } },
      loadLinks: () => new Map([["build", { profileId: "build", hostId: "ssh-build" }]]) });
    expect(request).toMatchObject({ source: "ssh", hostId: "build", appHostId: "ssh-build", backendProfileId: "build" });
  });

  it("refuses a broken native binding as the run path does (#2905)", () => {
    const breaks = [
      (source) => { source.binding.agentId = "agent-other"; },
      (source) => { source.binding.runtimeKindId = "runtime.other"; },
      (source) => { delete source.binding.sessionId; },
      (source) => { source.runtimeWorkspaceId = "not a token"; },
      (source) => { delete source.channelEpoch; },
      (source) => { source.terminalEpoch = 7; },
    ];
    for (const broken of breaks) {
      const run = fixture();
      broken(run.runtime.receipt.authority.authority);
      expect(() => currentRunPresentationPlan({ receipt: run.receipt }, run.runtime))
        .toThrow(expect.objectContaining({ code: "client_run_runtime_invalid" }));
      const app = appAgentFixture();
      broken(app.runtime.receipt.authority.authority);
      expect(() => agentRuntimePresentationRequest({ agent: { agentId: app.agentId, name: null }, currentRuntime: app.runtime,
        target: { state: "requested", spaceId: "s", windowLabel: "main" }, profile: app.backend.profile }))
        .toThrow(expect.objectContaining({ code: "client_run_runtime_invalid" }));
    }
  });

  it("refuses a runtime that is not stable or whose binding names another Agent", () => {
    const f = appAgentFixture();
    const options = { agent: { agentId: f.agentId, name: null }, target: { state: "requested", spaceId: "s", windowLabel: "main" },
      profile: f.backend.profile };
    expect(() => agentRuntimePresentationRequest({ ...options,
      currentRuntime: { ...f.runtime, state: "transitioning" } })).toThrow(expect.objectContaining({ code: "client_run_runtime_unavailable" }));
    f.runtime.receipt.authority.authority.binding.agentId = "agent-other";
    expect(() => agentRuntimePresentationRequest({ ...options, currentRuntime: f.runtime }))
      .toThrow(expect.objectContaining({ code: "client_run_runtime_invalid" }));
  });
});

describe("Agents the app lists, selected by name", () => {
  /** One listed Agent whose name ten earlier Runs in other projects used too,
   * and the registered account "acc-1", named Work. */
  function listedFixture({ listed = {}, others = [] } = {}) {
    const f = fixture();
    f.entry.name = "claude-1";
    f.entry.providerId = "claude";
    Object.assign(f.runtime.receipt, { providerId: "claude", providerConversationRef: "conversation-1" });
    f.runtime.projectionContext.agent.providerId = "claude";
    const earlier = Array.from({ length: 10 }, (_, i) => ({ ...f.entry, agentId: `agent-earlier-${i}`,
      projectId: `project-${i}`, operationId: `${f.entry.operationId}${i}` }));
    const runs = [f.entry, ...earlier];
    const profile = { schemaVersion: 1, providerId: "claude", referenceId: "acc-1", credentialGeneration: "generation-2" };
    f.requestBackend.mockImplementation(async (_profile, request) => {
      const { selector } = request.body;
      if (request.operation === "agent_spawn.list") return { result: { ...f.page, runs: runs.filter((run) =>
        !selector || [run.name, run.agentId, run.operationId].includes(selector)) } };
      if (request.operation === "agent_runtime.projection.inspect") return { result: request.body.agentId === f.entry.agentId
        ? f.runtime : { schemaVersion: 1, state: "unmanaged", agentId: request.body.agentId } };
      if (request.operation === "provider_recovery.get") return { result: { schemaVersion: 1, profiles: [profile],
        policy: { accounts: [{ name: "Work", profile }] } } };
      if (request.operation === "agent_runtime.transition") return { result: { schemaVersion: 1, receipt: {
        ...f.runtime.receipt, selectionRevision: 2, executionProfile: request.body.targetExecutionProfile } } };
      throw new Error(`Unexpected operation ${request.operation}`);
    });
    const registry = { state: "available", agents: [
      { id: f.entry.agentId, name: "claude-1", project: "app", provider: "claude", sessionId: "session-1",
        runtimeBinding: { source: "local", hostId: "local" }, ...listed }, ...others] };
    const collect = (args) => collectRunsCommand({ ...f, opts: parseRunsOptions(args), loadRegistry: () => registry });
    return { ...f, earlier, registry, collect };
  }
  const namesake = { id: "agent-namesake", name: "claude-1", project: "site", sessionId: "session-2" };
  const rawIds = (text) => text.split("\n").filter((line) => /agent-[0-9a-z]/u.test(line));

  it("switches the one listed Agent of a name that earlier Runs used, to an account by its name", async () => {
    const f = listedFixture();
    const preview = await f.collect(["switch-account", "claude-1", "--account", "Work"]);
    expect(preview).toMatchObject({ ok: true, run: { agentId: f.entry.agentId, selector: "claude-1" },
      accountSwitch: { state: "preview", account: "acc-1", accountLabel: "Work" } });
    // JSON keeps the exact command.
    expect(preview.accountSwitch.continuation.start.slice(0, 6)).toEqual(
      ["runtime", "switch", f.entry.agentId, "terminal", "--account", "acc-1"]);
    const text = formatRunsCommand(preview);
    expect(text.split("\n")[0]).toBe("claude-1: account Work (preview)");
    expect(text).toContain("Apply: dure runs switch-account claude-1 --account Work --confirm-restart\n");
    expect(text).not.toContain("acc-1");
    // Text names the Agent by name and one short ID (#2924); --json keeps the whole one.
    expect(rawIds(text)).toEqual([]);
    expect(text.split("\n")).toContain(`ID: ${f.entry.agentId.slice("agent-".length, "agent-".length + 8)}`);

    const applied = await f.collect(["switch-account", "claude-1", "--account", "Work", "--confirm-restart"]);
    expect(applied).toMatchObject({ accountSwitch: { state: "completed" } });
    expect(f.requestBackend.mock.calls.at(-1)[1].body).toMatchObject({ agentId: f.entry.agentId,
      targetExecutionProfile: { reference_id: "acc-1", credential_generation: "generation-2" } });
  });

  it("takes and prints project/name only when two listed Agents share the name", async () => {
    const f = listedFixture({ others: [namesake] });
    const refused = await f.collect(["show", "claude-1"]);
    expect(refused).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous",
      candidates: [{ agentId: f.entry.agentId, selector: "app/claude-1" }, { agentId: "agent-namesake", selector: "site/claude-1" }] } });
    expect(rawIds(formatRunsCommand(refused))).toEqual([]);
    const shown = await f.collect(["show", "app/claude-1"]);
    expect(shown).toMatchObject({ ok: true, run: { agentId: f.entry.agentId } });
    const text = formatRunsCommand(shown);
    expect(text.split("\n")[0]).toBe("app/claude-1: stable runtime selection");
    expect(text).toContain("Recover: dure runs resume app/claude-1\n");
    // Text names the Agent by name and one short ID (#2924); --json keeps the whole one.
    expect(rawIds(text)).toEqual([]);
    expect(text.split("\n")).toContain(`ID: ${f.entry.agentId.slice("agent-".length, "agent-".length + 8)}`);
  });

  it("quotes a display name that is not one plain word", async () => {
    const f = listedFixture({ listed: { displayName: "Fix the login" } });
    const text = formatRunsCommand(await f.collect(["show", "Fix the login"]));
    expect(text).toContain("Recover: dure runs resume 'Fix the login'\n");
  });

  it("does not take an Agent the app lists on another backend for a Run on this one", async () => {
    const f = listedFixture({ listed: { id: "agent-remote", runtimeBinding: { source: "ssh", hostId: "devbox" } } });
    const report = await f.collect(["show", "claude-1"]);
    // Only the Runs this backend recorded are left, and none is listed.
    expect(report).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous" } });
    expect(report.error.candidates.map((candidate) => candidate.agentId)).not.toContain("agent-remote");
  });

  it("keeps the ID for an earlier Run, whose name selects another Agent now", async () => {
    const f = listedFixture();
    const answer = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, request) =>
      request.operation === "agent_runtime.projection.inspect" && request.body.agentId === "agent-earlier-3"
        ? { result: JSON.parse(JSON.stringify(f.runtime).replaceAll(f.entry.agentId, "agent-earlier-3")) }
        : answer(profile, request));
    const text = formatRunsCommand(await f.collect(["show", "agent-earlier-3"]));
    expect(text.split("\n")[0]).toBe("claude-1: stable runtime selection");
    expect(text).toContain("Recover: dure runs resume agent-earlier-3");
  });

  it("lists Runs by name, with no Agent ID", async () => {
    const f = listedFixture({ others: [namesake] });
    const text = formatRunsCommand(await f.collect(["list"]));
    expect(text.split("\n")[1]).toBe("app/claude-1\tclaude\tunknown\tunknown\tsucceeded\t-");
    expect(rawIds(text)).toEqual([]);
  });

  it("keeps the exact command, and no other ID, for a switch whose outcome is unknown", async () => {
    const f = listedFixture();
    const answer = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, request) => {
      if (request.operation === "agent_runtime.transition") throw new BackendTransportError("backend_transport_timeout");
      return answer(profile, request);
    });
    const report = await f.collect(["switch-account", "claude-1", "--account", "Work", "--confirm-restart"]);
    expect(report.accountSwitch.state).toBe("unconfirmed");
    const text = formatRunsCommand(report);
    expect(text).toContain("Status: dure runs show claude-1\n");
    expect(rawIds(text)).toEqual([expect.stringMatching(/^Retry: dure runtime switch agent-.* --idempotency-key /u)]);
  });

  it("repeats a chosen backend in the commands it prints", async () => {
    const f = listedFixture();
    const text = formatRunsCommand(await f.collect(["show", "claude-1", "--backend", "local"]));
    expect(text).toContain("Recover: dure runs resume claude-1 --backend local\n");
  });

  it("refuses an account name two registered accounts share", async () => {
    const f = listedFixture();
    const answer = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, request) => {
      const response = await answer(profile, request);
      if (request.operation !== "provider_recovery.get") return response;
      const second = { ...response.result.profiles[0], referenceId: "acc-2",
        credentialGeneration: "generation-3" };
      response.result.profiles.push(second);
      response.result.policy.accounts.push({ name: "Work", profile: second });
      return response;
    });
    const report = await f.collect(["switch-account", "claude-1", "--account", "Work"]);
    expect(report).toMatchObject({ ok: false, error: { code: "account_switch_account_unavailable" } });
    expect(report.error.message).toContain("Several claude accounts on backend local are named Work. Usable accounts: acc-1, acc-2.");
  });
});

describe("Run selector ambiguity", () => {
  it("lists every matching Run with its project, launch state and exact retry command", async () => {
    const f = fixture();
    const other = { ...f.entry, agentId: "agent-other", projectId: "project-other", launchState: "failed",
      operationId: `${f.entry.operationId}z` };
    f.page.runs.push(other);
    const report = await collectRunsCommand({ ...f, opts: { rest: ["resume", f.entry.name], confirmRestart: true }, run: vi.fn() });
    expect(report).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous", candidates: [
      { agentId: f.entry.agentId, name: f.entry.name, projectId: f.entry.projectId, launchState: "succeeded",
        retry: ["runs", "resume", f.entry.agentId, "--backend", "local"] },
      { agentId: "agent-other", projectId: "project-other", launchState: "failed",
        retry: ["runs", "resume", "agent-other", "--backend", "local"] },
    ] } });
    // The failed launch's Agent has a runtime, so it is still a target.
    expect(f.requestBackend.mock.calls.map((c) => [c[1].operation, c[1].body.agentId])).toEqual([
      ["agent_spawn.list", undefined], ["agent_runtime.projection.inspect", "agent-other"], ["projects.list", undefined]]);
    expect(formatRunsCommand(report)).toContain("dure runs resume agent-other --backend local");
  });

  /** Same-named launches that stopped in `states`; the backend holds no
   * runtime for their Agents unless `withRuntime` names one. */
  function withStoppedLaunches(states, { withRuntime = [], inspectError } = {}) {
    const f = fixture();
    const stopped = states.map((launchState, i) => ({ ...f.entry, agentId: `agent-stopped-${i}`,
      operationId: `${f.entry.operationId}${i}`, launchState }));
    f.page.runs.push(...stopped);
    const answer = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, request) => {
      const agentId = request.body.agentId;
      if (request.operation !== "agent_runtime.projection.inspect" || !agentId.startsWith("agent-stopped-") ||
          withRuntime.includes(agentId)) return answer(profile, request);
      if (inspectError) throw inspectError;
      return { result: { schemaVersion: 1, state: "unmanaged", agentId } };
    });
    const inspected = () => f.requestBackend.mock.calls
      .filter((c) => c[1].operation === "agent_runtime.projection.inspect").map((c) => c[1].body.agentId);
    return { ...f, stopped, inspected };
  }

  it.each(["show", "resume", "switch-account"])(
    "does not let launches that stopped before their Agent had a runtime shadow the launched Run (%s)", async (action) => {
    const f = withStoppedLaunches(["retry_required", "failed"]);
    const report = await collectRunsCommand({ ...f, opts: { rest: [action, f.entry.name],
      ...(action === "switch-account" ? { account: "work" } : {}) }, run: vi.fn() });
    expect(report.error?.code).not.toBe("run_selector_ambiguous");
    expect(report.run).toEqual(f.entry);
    expect(f.inspected().slice(0, 2)).toEqual(["agent-stopped-0", "agent-stopped-1"]);
  });

  it("checks only stopped launches, so a launched Run's name costs no extra request", async () => {
    const f = withStoppedLaunches([]);
    f.page.runs.push({ ...f.entry, agentId: "agent-twin", operationId: `${f.entry.operationId}t` });
    const report = await collectRunsCommand(f);
    expect(report).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous" } });
    expect(f.inspected()).toEqual([]);
  });

  it("selects a retry_required launch whose Agent has a runtime over one that never had one", async () => {
    const f = withStoppedLaunches(["retry_required", "retry_required"], { withRuntime: ["agent-stopped-1"] });
    f.page.runs.shift();
    const report = await collectRunsCommand(f);
    expect(report.run).toEqual(f.stopped[1]);
    expect(report.error?.code).not.toBe("run_selector_ambiguous");
    expect(f.inspected().slice(0, 2)).toEqual(["agent-stopped-0", "agent-stopped-1"]);
  });

  it("still lists every stopped launch when none of the same-named Runs has a runtime", async () => {
    const f = withStoppedLaunches(["retry_required", "failed"]);
    f.page.runs.shift();
    const report = await collectRunsCommand(f);
    expect(report).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous", candidates: [
      { agentId: "agent-stopped-0", launchState: "retry_required" },
      { agentId: "agent-stopped-1", launchState: "failed" },
    ] } });
  });

  it("keeps a stopped launch as a candidate when its runtime cannot be read", async () => {
    const f = withStoppedLaunches(["retry_required"],
      { inspectError: new BackendTransportError("backend_transport_timeout") });
    const report = await collectRunsCommand(f);
    expect(report).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous", candidates: [
      { agentId: f.entry.agentId }, { agentId: "agent-stopped-0", launchState: "retry_required" },
    ] } });
  });

  it.each(["applying", "inspect_before_retry", "manual_intervention_required"])(
    "keeps a same-named %s launch as a candidate without reading its runtime", async (launchState) => {
    const f = withStoppedLaunches([launchState]);
    const report = await collectRunsCommand(f);
    expect(report).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous" } });
    expect(f.inspected()).toEqual([]);
  });
});

describe("project/name on a backend without the app", () => {
  /** `worker` in projects qa and web, which the backend's project records
   * name "checks" and "site"; no app lists either. */
  function twoProjects() {
    const terminal = (name, projectId) => ({ interactionProfile: "native_cli", projectId,
      sessionId: `session-${name}`, workspaceId: `workspace-${name}` });
    const f = sendBackend({
      agents: { "agent-qa": terminal("qa", "qa"), "agent-web": terminal("web", "web") },
      runs: [runOf({ agentId: "agent-qa", name: "worker", projectId: "qa", workspaceId: "workspace-qa" }),
        runOf({ agentId: "agent-web", name: "worker", projectId: "web", workspaceId: "workspace-web" })],
      projects: { qa: "checks", web: "site" },
    });
    const collect = (args) => collectRunsCommand({ opts: parseRunsOptions(args), resolveBackend: async () => f.backend,
      requestBackend: f.requestBackend });
    return { ...f, collect };
  }

  it("selects the Run whose Agent is in the project of that name, and names it so", async () => {
    const f = twoProjects();
    const shown = await f.collect(["show", "site/worker"]);
    expect(shown).toMatchObject({ ok: true, run: { agentId: "agent-web", selector: "site/worker" } });
    const text = formatRunsCommand(shown);
    expect(text.split("\n")[0]).toBe("site/worker: stable runtime selection");
    expect(text).toContain("Recover: dure runs resume site/worker");
  });

  it("lists a name both projects use with the project/name that selects each", async () => {
    const refused = await twoProjects().collect(["show", "worker"]);
    expect(refused).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous", candidates: [
      { agentId: "agent-qa", project: "checks", selector: "checks/worker" },
      { agentId: "agent-web", project: "site", selector: "site/worker" },
    ] } });
    expect(formatRunsCommand(refused).split("\n")).toEqual([
      "run_selector_ambiguous: 2 Runs match worker. Retry with one of them:",
      "  worker\tchecks\tsucceeded", "    dure runs show checks/worker --backend local",
      "  worker\tsite\tsucceeded", "    dure runs show site/worker --backend local",
    ]);
  });

  it("refuses a project the backend does not name", async () => {
    const refused = await twoProjects().collect(["show", "ops/worker"]);
    expect(refused).toMatchObject({ ok: false, error: { code: "run_not_found",
      message: "No project on backend local is named ops. List them with dure projects list --backend local." } });
  });
});

describe("Closed Agents", () => {
  function closedFixture(stage = "stopped") {
    const f = fixture();
    f.entry.providerId = "claude";
    f.runtime.receipt.providerId = "claude";
    f.runtime.projectionContext.agent.providerId = "claude";
    f.runtime.receipt.providerConversationRef = "conversation-closed";
    const closed = { schemaVersion: 1, state: "closed", agentId: f.entry.agentId, operationId: "close-operation",
      stage, projectionContext: f.runtime.projectionContext,
      source: { selectionRevision: 4, interactionProfile: "native_cli",
        launchSelection: { model: null, effort: null, permissionMode: "skip_permissions" } } };
    const profile = { schemaVersion: 1, providerId: "claude", referenceId: "work", credentialGeneration: "generation-2" };
    f.requestBackend.mockImplementation(async (_backend, request) => {
      if (request.operation === "agent_spawn.list") return { result: f.page };
      if (request.operation === "agent_runtime.projection.inspect") return { result: closed };
      if (request.operation === "provider_recovery.get") return { result: { schemaVersion: 1, profiles: [profile], policy: null } };
      if (request.operation === "agent_runtime.transition") return { result: { schemaVersion: 1, receipt: {
        ...f.runtime.receipt, selectionRevision: 5,
        executionProfile: request.body.targetExecutionProfile ?? { kind: "provider_default" } } } };
      throw new Error(`Unexpected operation ${request.operation}`);
    });
    return { ...f, closed, run: vi.fn() };
  }

  it.each([
    ["codex", "conversation-closed", true],
    ["claude", "conversation-closed", true],
    ["antigravity", "conversation-closed", false],
    ["codex", null, false],
  ])("shows and resumes a kept %s cloud Chat on %s only where supported", async (providerId, thread, supported) => {
    const f = closedFixture();
    const receipt = succeededStructuredReceipt(spawnRequest({ providerId, worktree: { kind: "cloud",
      ...(providerId === "antigravity" ? { environmentId: "project_a" } : {}) } }));
    f.entry.providerId = f.runtime.projectionContext.agent.providerId = f.runtime.receipt.providerId = providerId;
    f.closed.source.interactionProfile = "structured_protocol";
    f.closed.closedBy = "runtime_stop";
    f.closed.providerConversationRef = thread;
    f.runtime.receipt.authority = { interactionProfile: "structured_protocol", binding: receipt.completed[1].evidence.binding };
    const backend = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation((profile, request) => request.operation === "agent_spawn.status"
      ? { result: { schemaVersion: 1, receipt } } : backend(profile, request));
    const show = formatRunsCommand(await collectRunsCommand(f));
    const resume = await collectRunsCommand({ ...f, opts: { rest: ["resume", f.entry.name], confirmRestart: true } });
    if (!supported) {
      expect(show).not.toContain("runs resume");
      expect(show).toContain("You can still read its conversation.");
      expect(resume.ok).toBe(false);
      expect(formatRunsCommand(resume)).toContain("This cloud agent can't be restarted.");
      expect(operations(f)).not.toContain("agent_runtime.transition");
    } else {
      expect(show).toContain("Recover: dure runs resume");
      expect(resume).toMatchObject({ ok: true, recovery: { state: "completed", conversationId: "conversation-closed" } });
      expect(f.requestBackend.mock.calls.at(-1)[1].body).toEqual({ schemaVersion: 1, agentId: f.entry.agentId,
        targetInteractionProfile: "structured_protocol", expectedSourceRevision: 4 });
    }
  });

  it("rules out a missing cloud thread only once the Agent stops", async () => {
    const receipt = succeededStructuredReceipt(spawnRequest({ providerId: "codex", worktree: { kind: "cloud" } }));
    const requestBackend = vi.fn(async () => ({ result: { schemaVersion: 1, receipt } }));
    const asked = { run: { operationId: receipt.operationId, agentId: receipt.plan.agentId, providerId: "codex" },
      backend: { profile: { id: "local", transport: { kind: "local" } } }, requestBackend };
    const running = { state: "stable", receipt: { authority: { interactionProfile: "structured_protocol",
      binding: { providerConversationRef: null } } } };
    expect(await cloudResumeRefusal(asked, running)).toBeUndefined();
    expect(requestBackend).not.toHaveBeenCalled();
    expect(await cloudResumeRefusal(asked, running, { stopping: true })).toMatchObject({ code: "cloud_not_resumable" });
  });

  it("explains a cloud refusal from the backend without suggesting a retry", async () => {
    const f = closedFixture();
    f.closed.source.interactionProfile = "structured_protocol";
    f.closed.providerConversationRef = "conversation-closed";
    const backend = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation((profile, request) => {
      if (request.operation === "agent_runtime.transition") {
        throw new BackendTransportError("backend_transport_remote_error",
          { details: { code: "cloud_not_resumable", disposition: "terminal" } });
      }
      return backend(profile, request);
    });
    const result = await collectRunsCommand({ ...f, opts: { rest: ["resume", f.entry.name], confirmRestart: true } });
    expect(result).toMatchObject({ ok: false, error: { code: "cloud_not_resumable" } });
    const text = formatRunsCommand(result);
    expect(text).toContain("This cloud agent can't be restarted. You can still read its conversation.");
    expect(text).not.toContain("runs resume");
  });

  it("previews a stopped Agent's restart through the app's backend transition, then applies it once", async () => {
    const f = closedFixture();
    const preview = await collectRunsCommand({ ...f, opts: { rest: ["resume", f.entry.name] } });
    expect(preview).toMatchObject({ ok: true, recovery: { state: "preview", backendExecution: "not_requested" } });
    const c = preview.recovery.continuation;
    expect(c).toMatchObject({ kind: "runtime_restart", targetInteractionProfile: "native_cli", expectedSourceRevision: 4 });
    expect(c.start).toEqual(["runtime", "switch", f.entry.agentId, "terminal", "--expected-revision", "4",
      "--idempotency-key", c.requestId, "--backend", "local", "--json"]);
    expect(c.retry).toEqual(c.start);
    expect(formatRunsCommand(preview)).toContain(`Restart: dure runs resume ${f.entry.name} --confirm-restart`);
    expect(f.requestBackend.mock.calls.map((call) => call[1].operation)).toEqual(["agent_spawn.list", "agent_runtime.projection.inspect"]);

    f.requestBackend.mockClear();
    const applied = await collectRunsCommand({ ...f, opts: { rest: ["resume", f.entry.agentId], confirmRestart: true } });
    expect(applied).toMatchObject({ ok: true, recovery: { state: "completed", backendExecution: "completed",
      conversationId: "conversation-closed" } });
    expect(f.requestBackend.mock.calls.at(-1)[1]).toEqual({ requestId: applied.recovery.continuation.requestId,
      operation: "agent_runtime.transition", requiredCapabilities: ["agent_runtime.transition"],
      body: { schemaVersion: 1, agentId: f.entry.agentId, targetInteractionProfile: "native_cli", expectedSourceRevision: 4 } });
    expect(f.run).not.toHaveBeenCalled();
  });

  describe("with --permission-override (#4102)", () => {
    const resume = (f, permissionOverride, { command, run, ...rest } = {}) => collectRunsCommand({ ...f,
      ...(run && { command, run }), opts: { rest: ["resume", f.entry.name], permissionOverride, ...rest } });
    const transitions = (f) => f.requestBackend.mock.calls.map((call) => call[1])
      .filter((request) => request.operation === "agent_runtime.transition");
    /** closedFixture whose Agent runs, in `receipt`; a transition answers with the mode asked for. */
    function runningFixture(receipt = {}) {
      const f = closedFixture();
      Object.assign(f.runtime.receipt, { selectionRevision: 4, model: "opus", effort: "high", permissionMode: "default" }, receipt);
      const answer = f.requestBackend.getMockImplementation();
      f.requestBackend.mockImplementation(async (backend, request) => {
        if (request.operation === "agent_runtime.projection.inspect") return { result: f.runtime };
        if (request.operation === "agent_runtime.transition") return { result: { schemaVersion: 1, receipt: {
          ...f.runtime.receipt, selectionRevision: 5, ...request.body.targetLaunchSelection } } };
        return answer(backend, request);
      });
      return f;
    }

    it("checks only backend support for a requested approval restart", async () => {
      const f = runningFixture({ providerId: "oh-my-pi", permissionMode: "skip_permissions" });
      f.entry.providerId = f.runtime.projectionContext.agent.providerId = "oh-my-pi";
      const capability = "agent_spawn.command_approval.v1";
      const options = { confirmRestart: true };
      expect((await resume(f, "require_approvals", options)).error.message).toContain("is older");
      expect(transitions(f)).toHaveLength(0);
      f.backend.profile.expected = { capabilities: [capability] };
      expect((await resume(f, "require_approvals", options)).ok).toBe(true);
      expect(operations(f)).not.toContain(capability);
      expect(transitions(f)).toHaveLength(1);
    });

    it("previews and removes OpenCode bypass with a provider-rules notice", async () => {
      const f = runningFixture({ providerId: "opencode", permissionMode: "skip_permissions" });
      f.entry.providerId = f.runtime.projectionContext.agent.providerId = "opencode";
      const notice = "OpenCode runs commands without asking, unless you changed that in OpenCode.";
      const preview = await resume(f, "require_approvals");
      expect(preview).toMatchObject({ ok: true, recovery: { state: "preview" } });
      expect(formatRunsCommand(preview).split("\n")).toContain(notice);
      expect(transitions(f)).toEqual([]);
      const applied = await resume(f, "require_approvals", { confirmRestart: true });
      expect(applied).toMatchObject({ ok: true, recovery: { state: "completed" } });
      expect(applied.permissionNotice).toBe(notice);
      expect(formatRunsCommand(applied).split("\n")).toContain(notice);
      expect(transitions(f)).toMatchObject([{ body: { targetLaunchSelection: { permissionMode: "default" } } }]);
    });

    it("refuses an unsupported bypass before restarting Goose", async () => {
      const f = runningFixture({ providerId: "goose" });
      f.entry.providerId = f.runtime.projectionContext.agent.providerId = "goose";
      const report = await resume(f, "bypass_approvals", { confirmRestart: true });
      expect(report.error).toMatchObject({ code: "permission_mode_unsupported",
        message: "Goose does not support bypass_approvals." });
      expect(transitions(f)).toEqual([]);
    });

    it("previews, then restarts a running Agent once in that mode with its model and effort", async () => {
      const f = runningFixture();
      const preview = await resume(f, "bypass_approvals");
      expect(preview).toMatchObject({ ok: true, recovery: { state: "preview", backendExecution: "not_requested",
        continuation: { kind: "runtime_permission", expectedSourceRevision: 4 } } });
      expect(transitions(f)).toEqual([]);
      expect(formatRunsCommand(preview)).toContain(
        `Restart: dure runs resume ${f.entry.name} --permission-override bypass_approvals --confirm-restart`);
      const applied = await resume(f, "bypass_approvals", { confirmRestart: true });
      expect(applied).toMatchObject({ ok: true, recovery: { state: "completed" } });
      expect(transitions(f)).toEqual([{ requestId: applied.recovery.continuation.requestId,
        operation: "agent_runtime.transition", requiredCapabilities: ["agent_runtime.transition"],
        body: { schemaVersion: 1, agentId: f.entry.agentId, targetInteractionProfile: "native_cli", expectedSourceRevision: 4,
          targetLaunchSelection: { model: "opus", effort: "high", permissionMode: "skip_permissions" } } }]);
      expect(f.run).not.toHaveBeenCalled();
    });

    it.each([
      ["auto_edit", "auto_edit", { permissionMode: "auto_edit" }],
      ["the mode it had", "bypass_approvals", undefined],
    ])("restarts a stopped Agent in %s", async (_name, permissionOverride, targetLaunchSelection) => {
      const f = closedFixture();
      f.runtime.receipt.permissionMode = targetLaunchSelection?.permissionMode ?? "skip_permissions";
      expect(await resume(f, permissionOverride, { confirmRestart: true })).toMatchObject({ ok: true, recovery: { state: "completed" } });
      expect(transitions(f).map(({ body }) => body)).toEqual([{ schemaVersion: 1, agentId: f.entry.agentId,
        targetInteractionProfile: "native_cli", expectedSourceRevision: 4, ...(targetLaunchSelection && { targetLaunchSelection }) }]);
    });

    it("keeps a Chat Agent in Chat", async () => {
      const f = runningFixture({ authority: { interactionProfile: "structured_protocol", binding: { agentId: "agent" } } });
      expect(await resume(f, "auto_edit", { confirmRestart: true })).toMatchObject({ ok: true });
      expect(transitions(f)).toMatchObject([{ body: { targetInteractionProfile: "structured_protocol",
        targetLaunchSelection: { permissionMode: "auto_edit" } } }]);
    });

    it("recovers a Chat Agent that already has the mode as without the option", async () => {
      const f = runningFixture({ authority: { interactionProfile: "structured_protocol", binding: { agentId: "agent" } } });
      const plain = await collectRunsCommand({ ...f, opts: { rest: ["resume", f.entry.name] } });
      const same = await resume(f, "require_approvals");
      const without = ({ recovery: { continuation: { requestId, start, retry, ...rest } = {}, ...recovery }, ...report }) =>
        ({ ...report, recovery, rest });
      expect(without(same)).toEqual(without(plain));
      expect(JSON.stringify(same)).not.toContain("runtime_permission");
    });

    it("leaves a terminal Agent alone that runs in that mode, so the command can be repeated", async () => {
      const f = fixture();
      f.runtime.receipt.permissionMode = "auto_edit";
      const hmux = fakeHmuxJournal();
      const watch = vi.fn();
      const same = await resume({ ...f, watch }, "auto_edit", { confirmRestart: true, command: "hmux", run: hmux.run });
      expect(same).toMatchObject({ ok: true, recovery: { state: "unchanged" } });
      expect(watch).not.toHaveBeenCalled();
      expect(runsCommandExitCode(same)).toBe(0);
      expect(formatRunsCommand(same)).toContain("It already runs in this permission mode, so nothing was restarted.");
      expect(operations(f)).toEqual(["agent_spawn.list", "agent_runtime.projection.inspect", "agent_spawn.status"]);
      expect(hmux.calls.every((argv) => readOnlyNative(["hmux", ...argv]))).toBe(true);
    });

    it.each([
      ["Hmux doesn't answer", "local", "rehost_source_unobserved", "so nothing was stopped or started"],
      ["it runs on another host", "ssh", "rehost_preview_local_only", "already set to this permission mode"],
    ])("restarts nothing in that mode while %s", async (_name, kind, code, says) => {
      const f = fixture();
      f.runtime.receipt.permissionMode = "auto_edit";
      f.backend.profile = { ...f.backend.profile, transport: { kind } };
      const hmux = fakeHmuxJournal();
      const run = vi.fn(async (argv) => argv[3] === "show" ? { kind: "timeout" } : hmux.run(argv));
      const refused = await resume(f, "auto_edit", { confirmRestart: true, command: "hmux", run });
      expect(refused).toMatchObject({ ok: false, error: { code } });
      expect(refused.error.message).toContain(says);
      expect(run.mock.calls.every(([argv]) => readOnlyNative(argv))).toBe(true);
      expect(transitions(f)).toEqual([]);
    });

    it("says that a working Agent was refused, with nothing stopped", async () => {
      const f = runningFixture();
      const answer = f.requestBackend.getMockImplementation();
      f.requestBackend.mockImplementation(async (backend, request) => {
        if (request.operation === "agent_runtime.transition") throw new BackendTransportError("backend_transport_remote_error",
          { details: { code: "agent_runtime_source_busy", disposition: "terminal" } });
        return answer(backend, request);
      });
      const refused = await resume(f, "auto_edit", { confirmRestart: true });
      expect(refused).toMatchObject({ ok: false, recovery: { state: "refused", publication: "unchanged" } });
      const text = formatRunsCommand(refused);
      expect(text).toContain("Dure didn't restart this Agent, and nothing waits to try again.");
      expect(text).not.toContain("unconfirmed");
    });

    it("refuses a cloud Agent, which keeps its mode, before it offers a restart", async () => {
      const f = runningFixture({ authority: { interactionProfile: "structured_protocol",
        binding: { agentId: "agent", providerConversationRef: "conversation-closed" } } });
      const receipt = succeededStructuredReceipt(spawnRequest({ providerId: "codex", worktree: { kind: "cloud" } }));
      f.entry.providerId = f.runtime.projectionContext.agent.providerId = f.runtime.receipt.providerId = "codex";
      const answer = f.requestBackend.getMockImplementation();
      f.requestBackend.mockImplementation(async (backend, request) => request.operation === "agent_spawn.status"
        ? { result: { schemaVersion: 1, receipt } } : answer(backend, request));
      expect(await resume(f, "auto_edit")).toMatchObject({ ok: false, error: { code: "cloud_not_resumable",
        message: "A cloud agent keeps the permission mode it started with. Nothing was restarted." } });
    });

    it("doesn't call it done when the backend answers with another mode", async () => {
      const f = runningFixture();
      const answer = f.requestBackend.getMockImplementation();
      f.requestBackend.mockImplementation(async (backend, request) => request.operation === "agent_runtime.transition"
        ? { result: { schemaVersion: 1, receipt: { ...f.runtime.receipt, selectionRevision: 5 } } } : answer(backend, request));
      expect(await resume(f, "auto_edit", { confirmRestart: true })).toMatchObject({ ok: false,
        recovery: { state: "unknown" }, error: { code: "rehost_restart_unconfirmed" } });
    });

    it("sends a resting Agent to its wake first", async () => {
      const f = dormantFixture();
      const refused = await resume(f, "auto_edit", { confirmRestart: true });
      expect(refused).toMatchObject({ ok: false, error: { code: "rehost_native_source_unavailable" } });
      expect(refused.error.message).toContain(
        `Wake it with dure runs resume ${f.entry.agentId} --confirm-restart --backend local, then run this command again.`);
      expect(transitions(f)).toEqual([]);
    });

    it.each([
      ["an unknown mode", ["resume", "agent", "--permission-override", "skip_permissions"]],
      ["an empty mode", ["resume", "agent", "--permission-override", ""]],
      ["another action", ["show", "agent", "--permission-override", "auto_edit"]],
      ["a conversation resume", ["resume", "--conversation", "c", "--provider", "claude", "--permission-override", "auto_edit"]],
    ])("refuses %s before it asks the backend", async (_name, args) => {
      const f = fixture();
      expect(await collectRunsCommand({ ...f, opts: parseRunsOptions(args) })).toMatchObject({ ok: false,
        error: { code: "runs_request_invalid" } });
      expect(f.requestBackend).not.toHaveBeenCalled();
    });
  });

  it("restarts a stopped Agent with another account through the same transition", async () => {
    const f = closedFixture();
    const preview = await collectRunsCommand({ ...f, opts: { rest: ["switch-account", f.entry.name], account: "work" } });
    expect(preview).toMatchObject({ ok: true, accountSwitch: { state: "preview", conversationId: null, source: "stopped" } });
    const text = formatRunsCommand(preview);
    expect(text).toContain("This Agent is stopped. Apply restarts it with this account and its retained conversation.");
    expect(text).not.toContain("Background work the session started");
    expect(preview.accountSwitch.continuation.start).toEqual(["runtime", "switch", f.entry.agentId, "terminal",
      "--account", "work", "--credential-generation", "generation-2", "--expected-revision", "4",
      "--idempotency-key", preview.accountSwitch.continuation.requestId, "--backend", "local", "--json"]);
    const applied = await collectRunsCommand({ ...f, opts: { rest: ["switch-account", f.entry.name], account: "work", confirmRestart: true } });
    expect(applied).toMatchObject({ ok: true, accountSwitch: { state: "completed", conversationId: "conversation-closed" } });
    expect(f.requestBackend.mock.calls.at(-1)[1].body).toMatchObject({ expectedSourceRevision: 4, targetInteractionProfile: "native_cli" });
  });

  it("never offers an in-place restart for an Agent that dure remove removed, and names the conversation to continue", async () => {
    const f = closedFixture();
    Object.assign(f.closed, { closedBy: "agent_removal", providerConversationRef: "conversation-closed" });
    const resume = await collectRunsCommand({ ...f, opts: { rest: ["resume", f.entry.name] } });
    expect(resume).toMatchObject({ ok: false, error: { code: "rehost_native_source_unavailable" } });
    expect(resume.error.message).toContain("stopped and removed, for example by dure remove, so it cannot restart in place");
    expect(resume.error.message).toContain(
      `dure runs resume --conversation conversation-closed --provider claude --project ${f.entry.projectId}`);
    expect(resume.error.message).not.toContain("--worktree");
    expect(formatRunsCommand(resume)).not.toContain("Restart: dure runtime switch");
    const accountSwitch = await collectRunsCommand({ ...f, opts: { rest: ["switch-account", f.entry.name], account: "work", confirmRestart: true } });
    expect(accountSwitch).toMatchObject({ ok: false, error: { code: "account_switch_source_unavailable" } });
    expect(accountSwitch.error.message).toContain("cannot restart in place");
    expect(f.requestBackend.mock.calls.map((call) => call[1].operation)).not.toContain("agent_runtime.transition");

    delete f.closed.providerConversationRef;
    const unresumable = await collectRunsCommand({ ...f, opts: { rest: ["resume", f.entry.name] } });
    expect(unresumable.error.message).toContain("It retained no provider conversation to continue.");
  });

  it("names the worktree a removed Agent ran in, so its conversation continues in that folder", async () => {
    const f = closedFixture();
    const worktree = "/repo/.worktrees/it's-worker";
    f.closed.projectionContext = structuredClone(f.closed.projectionContext);
    f.closed.projectionContext.workspace.rootPath = worktree;
    Object.assign(f.closed, { closedBy: "agent_removal", providerConversationRef: "conversation-closed" });
    const resume = await collectRunsCommand({ ...f, opts: { rest: ["resume", f.entry.name] } });
    expect(resume).toMatchObject({ ok: false, error: { code: "rehost_native_source_unavailable" } });
    expect(resume.error.message).toContain(`--project ${f.entry.projectId} --worktree '/repo/.worktrees/it'\\''s-worker'`);
  });

  it("reports a past continuation separately from a live writer and still previews a manual restart", async () => {
    const f = closedFixture();
    const continuedIn = { agentId: "agent-2", name: "Later Agent" };
    Object.assign(f.closed, { closedBy: "runtime_stop", continuedIn });
    const show = await collectRunsCommand(f);
    expect(show).toMatchObject({ ok: true, continuedIn });
    expect(show).not.toHaveProperty("supersededBy");
    const text = formatRunsCommand(show);
    expect(text).toContain("This conversation continued in Later Agent");
    expect(text).toContain("dure runs open agent-2");
    expect(text).not.toMatch(/now runs|superseded|Recover:|Switch account:/);
    const resume = await collectRunsCommand({ ...f, opts: { rest: ["resume", f.entry.name] } });
    expect(resume).toMatchObject({ ok: true, recovery: { state: "preview", continuation: { kind: "runtime_restart" } } });
  });

  it("still restarts a close the runtime stop owns", async () => {
    const f = closedFixture();
    f.closed.closedBy = "runtime_stop";
    const preview = await collectRunsCommand({ ...f, opts: { rest: ["resume", f.entry.name] } });
    expect(preview.recovery.continuation).toMatchObject({ kind: "runtime_restart", expectedSourceRevision: 4 });
  });

  it("explains a close that has not stopped instead of a generic source error", async () => {
    const f = closedFixture("admitted");
    const resume = await collectRunsCommand({ ...f, opts: { rest: ["resume", f.entry.name], confirmRestart: true } });
    expect(resume).toMatchObject({ ok: false, error: { code: "rehost_native_source_unavailable" } });
    expect(resume.error.message).toContain("close is still in progress");
    const accountSwitch = await collectRunsCommand({ ...f, opts: { rest: ["switch-account", f.entry.name], account: "work", confirmRestart: true } });
    expect(accountSwitch).toMatchObject({ ok: false, error: { code: "account_switch_source_unavailable" } });
    expect(accountSwitch.error.message).toContain("close is still in progress");
    expect(f.requestBackend.mock.calls.map((call) => call[1].operation)).not.toContain("agent_runtime.transition");
  });

  it("says a restart refused while a change records its new session goes on by itself, as resume does (#3243)", async () => {
    const f = closedFixture();
    const answer = f.requestBackend.getMockImplementation();
    const recording = { schemaVersion: 1, state: "transitioning", agentId: f.entry.agentId, operationId: "move-operation",
      stage: "target_started", journalRevision: 3, projectionContext: f.runtime.projectionContext,
      targetInteractionProfile: "native_cli", targetExecutionProfile: { kind: "provider_default" } };
    let refused = false;
    f.requestBackend.mockImplementation(async (profile, request) => {
      if (request.operation === "agent_runtime.transition") {
        refused = true;
        throw new BackendTransportError("backend_transport_remote_error",
          { details: { code: "agent_runtime_transition_conflict", disposition: "terminal" } });
      }
      if (refused && request.operation === "agent_runtime.projection.inspect") return { result: recording };
      return answer(profile, request);
    });
    const resume = { ...f, opts: { rest: ["resume", f.entry.name], confirmRestart: true } };
    const report = await collectRunsCommand(resume);
    const underWay = "A runtime change (operation move-operation) is recording this Agent's new session. " +
      `Dure goes on with it by itself; dure runtime get ${f.entry.agentId} shows when it is done.`;
    expect(report).toMatchObject({ ok: false, error: { code: "rehost_native_source_unavailable" } });
    expect(report.error.message).toContain(underWay);
    expect(report.recovery.state).toBeUndefined();
    expect(runsCommandExitCode(report)).toBe(2);
    const text = formatRunsCommand(report);
    // Text names the Agent as the person selected it.
    expect(text).toContain(underWay.replace(f.entry.agentId, f.entry.name));
    expect(text).not.toContain("backend unconfirmed");
    expect(text).not.toContain("Retry");
    expect(operations(f).filter((operation) => operation === "agent_runtime.transition")).toHaveLength(1);

    // A resume that reads the change before it switches refuses the same way.
    const first = await collectRunsCommand(resume);
    expect(first.recovery).toEqual(report.recovery);
    expect(runsCommandExitCode(first)).toBe(2);
    expect(formatRunsCommand(first)).toBe(text);
    expect(operations(f).filter((operation) => operation === "agent_runtime.transition")).toHaveLength(1);
  });
});

describe("Unfinished runtime changes", () => {
  const REPAIR_INTENT = "agent_runtime.repair_intent.inspect.v1";

  /** An account switch whose Chat target did not start: the backend parks it
   * as repair_required, with the stopped source in its repair intent. */
  function parkedFixture({ intent: changeIntent = () => {} } = {}) {
    const f = fixture();
    f.entry.providerId = "claude";
    f.runtime.projectionContext.agent.providerId = "claude";
    const parked = { schemaVersion: 1, state: "transitioning", agentId: f.entry.agentId,
      projectionContext: f.runtime.projectionContext, operationId: "switch-operation", stage: "repair_required",
      journalRevision: 3, targetInteractionProfile: "structured_protocol",
      targetExecutionProfile: { kind: "credential_reference", reference_id: "work", credential_generation: "generation-2" },
      targetFailure: { kind: "launch_failed", providerCode: "claude_conversation_host_attach_failed" } };
    const intent = { schemaVersion: 1, state: "repair_required", agentId: f.entry.agentId,
      operationId: "switch-operation", journalRevision: 3, sourceSelectionRevision: 1,
      sourceInteractionProfile: "structured_protocol", sourceExecutionProfile: { kind: "provider_default" },
      sourceLaunchSelection: { model: null, effort: null, permissionMode: "skip_permissions" },
      targetInteractionProfile: "structured_protocol", targetExecutionProfile: parked.targetExecutionProfile,
      targetLaunchSelection: { model: null, effort: null, permissionMode: "skip_permissions" },
      targetFailure: parked.targetFailure };
    changeIntent(intent);
    const profile = { schemaVersion: 1, providerId: "claude", referenceId: "work", credentialGeneration: "generation-2" };
    f.requestBackend.mockImplementation(async (_profile, request) => {
      if (request.operation === "agent_spawn.list") return { result: f.page };
      if (request.operation === "agent_runtime.projection.inspect") return { result: parked };
      if (request.operation === REPAIR_INTENT) return { result: intent };
      if (request.operation === "provider_recovery.get") return { result: { schemaVersion: 1, profiles: [profile], policy: null } };
      if (request.operation === "agent_runtime.transition") return { result: { schemaVersion: 1, receipt: {
        schemaVersion: 1, agentId: f.entry.agentId, providerId: "claude", selectionRevision: 2,
        executionProfile: { kind: "provider_default" }, providerConversationRef: "conversation-1",
        authority: { interactionProfile: "structured_protocol", binding: {} },
        transitionLineage: { operationId: "repair-operation", predecessorOperationId: "switch-operation" } } } };
      throw new Error(`Unexpected operation ${request.operation}`);
    });
    return { ...f, parked, intent, run: vi.fn(), opts: { rest: ["resume", f.entry.name] } };
  }

  it("previews restarting an Agent whose change did not start, from the backend's repair intent", async () => {
    const f = parkedFixture();
    const report = await collectRunsCommand(f);
    expect(report).toMatchObject({ ok: true, recovery: { state: "preview", backendExecution: "not_requested",
      continuation: { kind: "runtime_repair", targetInteractionProfile: "structured_protocol",
        expectedSourceRevision: 1, expectedOperationId: "switch-operation" } } });
    const c = report.recovery.continuation;
    expect(c.start).toEqual(["runtime", "switch", f.entry.agentId, "chat", "--expected-revision", "1",
      "--expected-operation-id", "switch-operation", "--idempotency-key", c.requestId, "--backend", "local", "--json"]);
    expect(c.retry).toEqual(c.start);
    expect(operations(f)).toEqual(["agent_spawn.list", "agent_runtime.projection.inspect", REPAIR_INTENT]);
    expect(f.requestBackend.mock.calls[2][1]).toEqual({ operation: REPAIR_INTENT, requiredCapabilities: [REPAIR_INTENT],
      body: { schemaVersion: 1, agentId: f.entry.agentId, operationId: "switch-operation", expectedJournalRevision: 3 } });
    const text = formatRunsCommand(report);
    expect(text).toContain("did not start its provider, so nothing is running");
    expect(text).toContain("as it was before that change, with the same account, mode, folder and conversation");
    expect(text).toContain(`Restart: dure runs resume ${f.entry.name} --confirm-restart`);
    expect(f.run).not.toHaveBeenCalled();
  });

  it("replaces exactly the failed change with its source, keeping the source's account", async () => {
    const f = parkedFixture();
    const report = await collectRunsCommand({ ...f, opts: { rest: ["resume", f.entry.agentId], confirmRestart: true } });
    expect(report).toMatchObject({ ok: true, recovery: { state: "completed", backendExecution: "completed",
      publication: "published", conversationId: "conversation-1" } });
    expect(runsCommandExitCode(report)).toBe(0);
    expect(f.requestBackend.mock.calls.at(-1)[1]).toEqual({ requestId: report.recovery.continuation.requestId,
      operation: "agent_runtime.transition", requiredCapabilities: ["agent_runtime.transition"],
      body: { schemaVersion: 1, agentId: f.entry.agentId, targetInteractionProfile: "structured_protocol",
        expectedSourceRevision: 1, expectedOperationId: "switch-operation" } });
    expect(f.run).not.toHaveBeenCalled();
  });

  it("puts the failed change's source back in the permission mode asked for, and says so again when that fails", async () => {
    const f = parkedFixture();
    const answer = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, request) => {
      if (request.operation === "agent_runtime.transition") {
        throw new BackendTransportError("backend_transport_remote_error",
          { details: { code: "agent_runtime_repair_required", disposition: "terminal" } });
      }
      return answer(profile, request);
    });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, permissionOverride: "auto_edit", confirmRestart: true } });
    const asked = f.requestBackend.mock.calls.map((call) => call[1])
      .filter((request) => request.operation === "agent_runtime.transition");
    expect(asked).toMatchObject([{ body: { targetInteractionProfile: "structured_protocol", expectedSourceRevision: 1,
      expectedOperationId: "switch-operation",
      targetLaunchSelection: { permissionMode: "auto_edit" } } }]);
    expect(formatRunsCommand(report)).toContain(
      `Resume again: dure runs resume ${f.entry.name} --permission-override auto_edit --confirm-restart`);
    // The mode the source had is asked for by naming none, which keeps the session's own model.
    await collectRunsCommand({ ...f, opts: { ...f.opts, permissionOverride: "bypass_approvals", confirmRestart: true } });
    expect(f.requestBackend.mock.calls.map((call) => call[1])
      .filter((request) => request.operation === "agent_runtime.transition").at(-1).body).not.toHaveProperty("targetLaunchSelection");
  });

  it.each([
    ["names another operation", (intent) => { intent.operationId = "other-operation"; }],
    ["is at another journal revision", (intent) => { intent.journalRevision = 4; }],
    ["has no source revision", (intent) => { delete intent.sourceSelectionRevision; }],
    ["is no longer parked", (intent) => { intent.state = "admitted"; }],
  ])("starts nothing when the repair intent %s", async (_case, change) => {
    const f = parkedFixture({ intent: change });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: false, error: { code: "agent_runtime_repair_intent_invalid" } });
    expect(report.error.message).toContain("nothing was started");
    expect(operations(f)).not.toContain("agent_runtime.transition");
  });

  it("says why a restart that did not start either failed, and resumes again instead of replaying it", async () => {
    const f = parkedFixture();
    const answer = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, request) => {
      if (request.operation === "agent_runtime.transition") {
        throw new BackendTransportError("backend_transport_remote_error",
          { details: { code: "agent_runtime_repair_required", disposition: "terminal" } });
      }
      return answer(profile, request);
    });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: false, recovery: { state: "failed", backendExecution: "failed",
      publication: "unchanged", error: { remoteCode: "agent_runtime_repair_required",
        targetFailure: "launch_failed (claude_conversation_host_attach_failed)" } } });
    expect(runsCommandExitCode(report)).toBe(2);
    expect(operations(f).slice(-2)).toEqual(["agent_runtime.transition", "agent_runtime.projection.inspect"]);
    const text = formatRunsCommand(report);
    expect(text).toContain("The restart didn't start the provider " +
      "(launch_failed (claude_conversation_host_attach_failed)), so nothing is running now.");
    expect(text).toContain(`Resume again: dure runs resume ${f.entry.name} --confirm-restart`);
    expect(text).not.toContain("the backend rejected the request");
    expect(text).not.toContain("Retry");
  });

  it("leads a stopped Agent's resume refused for a conversation writer conflict to the Agent holding it", async () => {
    const f = fixture();
    const holderSession = { sessionId: "session-observer", workspaceId: "workspace-observer" };
    const source = f.runtime.receipt.authority.authority;
    const closed = {
      schemaVersion: 1, state: "closed", agentId: f.entry.agentId,
      projectionContext: f.runtime.projectionContext, operationId: "stop-operation", stage: "stopped",
      closedBy: "user", providerConversationRef: "conversation-1",
      source: { selectionRevision: 1, interactionProfile: "native_cli",
        executionProfile: { kind: "provider_default" } },
    };
    const parked = {
      schemaVersion: 1, state: "transitioning", agentId: f.entry.agentId,
      projectionContext: f.runtime.projectionContext, operationId: "restart-operation",
      stage: "repair_required", journalRevision: 2, targetInteractionProfile: "native_cli",
      targetExecutionProfile: { kind: "provider_default" }, providerConversationRef: "conversation-1",
      targetFailure: { kind: "launch_failed", providerCode: "hmux_managed_conversation_writer_conflict" },
    };
    const observerRuntime = {
      ...f.runtime,
      projectionContext: { ...f.runtime.projectionContext,
        agent: { ...f.runtime.projectionContext.agent, agentId: "agent-observer" } },
      receipt: { ...f.runtime.receipt, agentId: "agent-observer", authority: { ...f.runtime.receipt.authority,
        authority: { ...source, runtimeWorkspaceId: holderSession.workspaceId,
          binding: { ...source.binding, agentId: "agent-observer", sessionId: holderSession.sessionId } } } },
    };
    let switched = false;
    const backend = { profile: { id: "local", transport: { kind: "local" }, expected: {
      capabilities: ["agent_spawn.list", "agent_runtime.projection.inspect", "agent_runtime.transition",
        NATIVE_SESSION_RESOLVE_CAPABILITY] } }, transportOptions: {} };
    f.requestBackend.mockImplementation(async (_profile, request) => {
      if (request.operation === "agent_spawn.list") return { result: f.page };
      if (request.operation === "agent_runtime.transition") {
        switched = true;
        throw new BackendTransportError("backend_transport_remote_error",
          { details: { code: "agent_runtime_repair_required", disposition: "terminal" } });
      }
      if (request.operation === "agent_runtime.projection.inspect") {
        if (request.body.agentId === "agent-observer") return { result: observerRuntime };
        return { result: switched ? parked : closed };
      }
      if (request.operation === NATIVE_SESSION_RESOLVE_CAPABILITY) {
        return { result: { schemaVersion: 1, sessionId: holderSession.sessionId, complete: true,
          agents: [{ agentId: "agent-observer", workspaceId: holderSession.workspaceId, bindingGeneration: 1 }] } };
      }
      throw new Error(`Unexpected operation ${request.operation}`);
    });
    const run = vi.fn(async (argv) => {
      if (argv[2] === "session" && argv[3] === "conversation" && argv[4] === "conversation-1") {
        return { kind: "success", stdout: JSON.stringify({ schema: "hmux-conversation-sessions-v1", complete: true,
          sessions: [{ ...holderSession, health: "healthy", conversation: "this" }] }) };
      }
      throw new Error(`Unexpected native command: ${argv.join(" ")}`);
    });
    const report = await collectRunsCommand({ ...f, resolveBackend: async () => backend,
      opts: { rest: ["resume", f.entry.name], confirmRestart: true }, command: "hmux", run });
    expect(report).toMatchObject({ ok: false, recovery: { state: "refused", backendExecution: "refused",
      publication: "unchanged", writer: holderSession,
      heldBy: { agentId: "agent-observer", ...holderSession, state: "running" },
      error: { remoteCode: "agent_runtime_repair_required",
        targetFailure: "launch_failed (hmux_managed_conversation_writer_conflict)" } } });
    expect(runsCommandExitCode(report)).toBe(2);
    const text = formatRunsCommand(report);
    expect(text).toContain("Agent agent-observer runs this conversation now: " +
      `its session ${holderSession.workspaceId}/${holderSession.sessionId} wrote it after this Agent's, ` +
      "so Hmux started nothing here. Open that Agent, below, to continue there.");
    expect(text).toContain(`${f.entry.name}: refused (backend refused)`);
    expect(text).toContain("Open: dure runs open agent-observer --space <space-id>");
    expect(text).not.toContain("The restart didn't start the provider");
    expect(text).not.toContain("dure feedback");
    expect(text).not.toContain("Resume again:");
    expect(text).not.toContain("Retry");
    const named = formatManagedRehostNamed(report.recovery, "local");
    expect(named).toContain("Open: dure runs open agent-observer --backend local --space <space-id>");
    expect(named).not.toContain("Retry the original request");
  });

  it("refuses a stopped Agent's writer conflict without repair or feedback copy when no single holder can be named", async () => {
    const f = fixture();
    const holderSession = { sessionId: "session-unowned", workspaceId: "workspace-unowned" };
    const closed = {
      schemaVersion: 1, state: "closed", agentId: f.entry.agentId,
      projectionContext: f.runtime.projectionContext, operationId: "stop-operation", stage: "stopped",
      closedBy: "user", providerConversationRef: "conversation-1",
      source: { selectionRevision: 1, interactionProfile: "native_cli",
        executionProfile: { kind: "provider_default" } },
    };
    const parked = {
      schemaVersion: 1, state: "transitioning", agentId: f.entry.agentId,
      projectionContext: f.runtime.projectionContext, operationId: "restart-operation",
      stage: "repair_required", journalRevision: 2, targetInteractionProfile: "native_cli",
      targetExecutionProfile: { kind: "provider_default" }, providerConversationRef: "conversation-1",
      targetFailure: { kind: "launch_failed", providerCode: "hmux_managed_conversation_writer_conflict" },
    };
    const backend = { profile: { id: "local", transport: { kind: "local" }, expected: {
      capabilities: ["agent_spawn.list", "agent_runtime.projection.inspect", "agent_runtime.transition",
        NATIVE_SESSION_RESOLVE_CAPABILITY] } }, transportOptions: {} };
    const runCase = async (run) => {
      let switched = false;
      f.requestBackend.mockImplementation(async (_profile, request) => {
        if (request.operation === "agent_spawn.list") return { result: f.page };
        if (request.operation === "agent_runtime.transition") {
          switched = true;
          throw new BackendTransportError("backend_transport_remote_error",
            { details: { code: "agent_runtime_repair_required", disposition: "terminal" } });
        }
        if (request.operation === "agent_runtime.projection.inspect") return { result: switched ? parked : closed };
        if (request.operation === NATIVE_SESSION_RESOLVE_CAPABILITY) {
          return { result: { schemaVersion: 1, sessionId: holderSession.sessionId, complete: true, agents: [] } };
        }
        throw new Error(`Unexpected operation ${request.operation}`);
      });
      return collectRunsCommand({ ...f, resolveBackend: async () => backend,
        opts: { rest: ["resume", f.entry.name], confirmRestart: true }, command: "hmux", run });
    };
    const namedSession = await runCase(vi.fn(async () => ({ kind: "success", stdout: JSON.stringify({
      schema: "hmux-conversation-sessions-v1", complete: true,
      sessions: [{ ...holderSession, health: "healthy", conversation: "this" }] }) })));
    expect(namedSession).toMatchObject({ ok: false, recovery: { state: "refused", backendExecution: "refused",
      writer: holderSession } });
    expect(namedSession.recovery.heldBy).toBeUndefined();
    const namedText = formatRunsCommand(namedSession);
    expect(namedText).toContain(`Another session ${holderSession.workspaceId}/${holderSession.sessionId}`);
    expect(namedText).toContain("dure ls");
    expect(namedText).not.toContain("dure feedback");
    expect(namedText).not.toContain("Resume again:");

    const unknownSession = await runCase(vi.fn(async () => ({ kind: "timeout" })));
    expect(unknownSession).toMatchObject({ ok: false, recovery: { state: "refused", backendExecution: "refused" } });
    expect(unknownSession.recovery.writer).toBeUndefined();
    expect(unknownSession.recovery.heldBy).toBeUndefined();
    const unknownText = formatRunsCommand(unknownSession);
    expect(unknownText).toContain("Another session holds this conversation now, so Hmux started nothing here.");
    expect(unknownText).toContain("dure ls");
    expect(unknownText).not.toContain("dure feedback");
    expect(unknownText).not.toContain("Resume again:");
  });

  it("leads a repeated resume of a writer-conflict parked Agent to the holding Agent too", async () => {
    const f = parkedFixture({
      intent: (intent) => { intent.sourceInteractionProfile = "native_cli"; },
    });
    f.parked.providerConversationRef = "conversation-1";
    f.parked.targetFailure = { kind: "launch_failed", providerCode: "hmux_managed_conversation_writer_conflict" };
    const holderSession = { sessionId: "session-observer", workspaceId: "workspace-observer" };
    const source = f.runtime.receipt.authority.authority;
    const observerRuntime = {
      ...f.runtime,
      projectionContext: { ...f.runtime.projectionContext,
        agent: { ...f.runtime.projectionContext.agent, agentId: "agent-observer" } },
      receipt: { ...f.runtime.receipt, agentId: "agent-observer", providerId: "claude",
        authority: { ...f.runtime.receipt.authority,
          authority: { ...source, runtimeWorkspaceId: holderSession.workspaceId,
            binding: { ...source.binding, agentId: "agent-observer", sessionId: holderSession.sessionId } } } },
    };
    const answer = f.requestBackend.getMockImplementation();
    const backend = { profile: { id: "local", transport: { kind: "local" }, expected: {
      capabilities: ["agent_spawn.list", "agent_runtime.projection.inspect", "agent_runtime.transition",
        REPAIR_INTENT, NATIVE_SESSION_RESOLVE_CAPABILITY] } }, transportOptions: {} };
    f.requestBackend.mockImplementation(async (profile, request) => {
      if (request.operation === "agent_runtime.transition") {
        throw new BackendTransportError("backend_transport_remote_error",
          { details: { code: "agent_runtime_repair_required", disposition: "terminal" } });
      }
      if (request.operation === "agent_runtime.projection.inspect" && request.body.agentId === "agent-observer") {
        return { result: observerRuntime };
      }
      if (request.operation === NATIVE_SESSION_RESOLVE_CAPABILITY) {
        return { result: { schemaVersion: 1, sessionId: holderSession.sessionId, complete: true,
          agents: [{ agentId: "agent-observer", workspaceId: holderSession.workspaceId, bindingGeneration: 1 }] } };
      }
      return answer(profile, request);
    });
    const run = vi.fn(async () => ({ kind: "success", stdout: JSON.stringify({
      schema: "hmux-conversation-sessions-v1", complete: true,
      sessions: [{ ...holderSession, health: "healthy", conversation: "this" }] }) }));
    const report = await collectRunsCommand({ ...f, resolveBackend: async () => backend,
      opts: { ...f.opts, confirmRestart: true }, command: "hmux", run });
    expect(report).toMatchObject({ ok: false, recovery: { state: "refused", backendExecution: "refused",
      writer: holderSession, heldBy: { agentId: "agent-observer", ...holderSession, state: "running" } } });
    const text = formatRunsCommand(report);
    expect(text).toContain("Open: dure runs open agent-observer --space <space-id>");
    expect(text).not.toContain("dure feedback");
    expect(text).not.toContain("Resume again:");
  });

  it("starts nothing on a backend that cannot describe the failed change", async () => {
    const f = parkedFixture();
    const answer = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, request) => {
      if (request.operation === REPAIR_INTENT) {
        throw new BackendTransportError("backend_transport_capability_missing", { details: { capability: REPAIR_INTENT } });
      }
      return answer(profile, request);
    });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: false, error: { code: "backend_transport_capability_missing" } });
    expect(operations(f)).not.toContain("agent_runtime.transition");
  });

  it("points an account switch on a parked Agent to resume instead of back to runtime get", async () => {
    const f = parkedFixture();
    const report = await collectRunsCommand({ ...f, opts: { rest: ["switch-account", f.entry.name], account: "work",
      confirmRestart: true } });
    expect(report).toMatchObject({ ok: false, error: { code: "account_switch_source_unavailable" } });
    expect(report.error.message).toContain("did not start its provider (operation switch-operation), so nothing is running");
    expect(report.error.message).toContain(`dure runs resume ${f.entry.agentId}`);
    expect(operations(f)).not.toContain("agent_runtime.transition");
  });
});

describe("Chat Agents", () => {
  const RECOVER = ["agent_conversation.recover", "agent_conversation.recover.provider_exit.v1"];

  /** A stable Chat selection; `recover` answers the backend's agent_conversation.recover. */
  function chatFixture(recover = (request) => ({ result: { schemaVersion: 1, binding: {
    ...request.body.expectedBinding, runtime: { runtimeGeneration: "runtime-2", providerEpoch: "provider-2" },
    bindingRevision: 2, updatedAtMs: 2 } } })) {
    const f = fixture();
    const binding = { schemaVersion: 1, interactionSessionId: "interaction-1", agentId: f.entry.agentId,
      providerId: f.entry.providerId, executionProfile: { kind: "provider_default" },
      providerConversationRef: "conversation-1",
      runtime: { runtimeGeneration: "runtime-1", providerEpoch: "provider-1" }, timelineEpoch: "timeline-1",
      bindingRevision: 1, historyComplete: true, createdAtMs: 1, updatedAtMs: 1 };
    f.runtime.receipt.authority = { interactionProfile: "structured_protocol", binding };
    f.requestBackend.mockImplementation(async (_profile, request) => {
      if (request.operation === "agent_spawn.list") return { result: f.page };
      if (request.operation === "agent_runtime.projection.inspect") return { result: f.runtime };
      if (request.operation === "agent_conversation.recover") return recover(request);
      throw new Error(`Unexpected operation ${request.operation}`);
    });
    return { ...f, binding, run: vi.fn(), opts: { rest: ["resume", f.entry.name] } };
  }

  it("previews the backend's recover instead of refusing a Chat Agent, without touching it", async () => {
    const f = chatFixture();
    const report = await collectRunsCommand(f);
    expect(report).toMatchObject({ ok: true, recovery: { state: "preview", backendExecution: "not_requested",
      continuation: { kind: "runtime_recover", expectedBinding: f.binding } } });
    const c = report.recovery.continuation;
    expect(c.start).toEqual(["runs", "resume", f.entry.agentId, "--confirm-restart", "--backend", "local", "--json"]);
    expect(c.retry).toEqual(c.start);
    expect(c.status).toEqual(["runtime", "get", f.entry.agentId, "--backend", "local", "--json"]);
    expect(operations(f)).toEqual(["agent_spawn.list", "agent_runtime.projection.inspect"]);
    expect(f.run).not.toHaveBeenCalled();
    const text = formatRunsCommand(report);
    expect(text).toContain("If its provider process ended, the backend relaunches it on the same conversation");
    expect(text).toContain("Recover: dure runs resume");
  });

  it("relaunches a Chat Agent whose provider ended through the backend's recover, fenced to the observed binding", async () => {
    const f = chatFixture();
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: true, recovery: { state: "completed", backendExecution: "completed",
      publication: "published", relaunched: true, conversationId: "conversation-1" } });
    expect(runsCommandExitCode(report)).toBe(0);
    expect(operations(f)).toEqual(["agent_spawn.list", "agent_runtime.projection.inspect", "agent_conversation.recover"]);
    expect(f.requestBackend.mock.calls[2][1]).toEqual({ requestId: report.recovery.continuation.requestId,
      operation: "agent_conversation.recover", requiredCapabilities: RECOVER,
      body: { schemaVersion: 1, expectedBinding: f.binding } });
    expect(f.run).not.toHaveBeenCalled();
    expect(formatRunsCommand(report)).toContain("Its provider had ended. The backend relaunched it on the same conversation.");
  });

  it("reports that nothing restarted when the backend finds the provider running", async () => {
    const f = chatFixture((request) => ({ result: { schemaVersion: 1, binding: request.body.expectedBinding } }));
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: true, recovery: { state: "completed", relaunched: false, publication: "unchanged" } });
    expect(formatRunsCommand(report)).toContain("The backend finds its provider running, so nothing was restarted.");
  });

  it("waits for recover longer than the backend may take to answer it, whatever the saved profile says", async () => {
    const f = chatFixture();
    f.backend.profile = { ...f.backend.profile, deadlineMs: 10_000 };
    await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    const [profile, request, options] = f.requestBackend.mock.calls[2];
    expect(request.operation).toBe("agent_conversation.recover");
    expect(Math.min(profile.deadlineMs, options?.deadlineMs ?? profile.deadlineMs)).toBe(185_000);
  });

  it("recovers a Chat Agent on an SSH backend from here, without Hmux", async () => {
    const f = chatFixture();
    f.backend.profile = { id: "remote", transport: { kind: "ssh" } };
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: true, recovery: { state: "completed", relaunched: true } });
    expect(report.recovery.continuation.start).toContain("remote");
    expect(f.run).not.toHaveBeenCalled();
  });

  it("refuses on a backend whose recover cannot relaunch an ended provider, rather than calling it running", async () => {
    const f = chatFixture(() => {
      throw new BackendTransportError("backend_transport_capability_missing",
        { details: { capability: "agent_conversation.recover.provider_exit.v1" } });
    });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: false, recovery: { state: "unknown", backendExecution: "unconfirmed" },
      error: { code: "backend_transport_capability_missing" } });
    expect(report.recovery.relaunched).toBeUndefined();
    expect(runsCommandExitCode(report)).toBe(2);
    const text = formatRunsCommand(report);
    expect(text).toContain("This backend cannot relaunch a Chat Agent whose provider ended. Update Dure on that host");
    expect(text).not.toContain("nothing was restarted.\n");
    expect(text).toContain(`Retry after checking status: dure runs resume ${f.entry.name} --confirm-restart`);
  });

  it.each([
    ["agent_conversation_conflict", "runtime changed since it was read"],
    ["agent_conversation_runtime_unavailable", "could not relaunch this Agent's provider now"],
  ])("explains a %s refusal and keeps the retry", async (code, guidance) => {
    const f = chatFixture(() => {
      throw new BackendTransportError("backend_transport_remote_error", { details: { code } });
    });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: false, error: { remoteCode: code } });
    const text = formatRunsCommand(report);
    expect(text).toContain(`${code}: `);
    expect(text).toContain(guidance);
    expect(text).toContain(`Status: dure runs show ${f.entry.name}`);
  });

  const STALE = "The session's account was registered again since the session started";
  const CHOOSE_AGAIN = () => "Nothing was restarted. Switch it to that account again to resume with it.";
  const MISSING = "its folder is missing from the accounts in this backend's Dure home";
  const ONCE_USABLE = () => "Nothing was restarted. Once that account can be used again, run the same command again.";
  // A switch to the account a Codex session names answers that nothing changed.
  const NO_STEP = () => "the one the session names. Nothing was restarted.";
  const refusedFor = (code, reasonCode) => chatFixture(() => {
    throw new BackendTransportError("backend_transport_remote_error", { details: { code, reasonCode } });
  });

  it.each([
    ["agent_conversation_conflict", "managed_provider_credential_stale", STALE, CHOOSE_AGAIN],
    ["agent_conversation_conflict", "claude_conversation_credential_stale", STALE, CHOOSE_AGAIN],
    ["agent_conversation_conflict", "codex_app_server_credential_stale", "runs on another account folder", NO_STEP],
    ["agent_conversation_runtime_unavailable", "managed_provider_credential_unavailable", MISSING, ONCE_USABLE],
    ["agent_conversation_runtime_unavailable", "claude_conversation_credential_unavailable", MISSING, ONCE_USABLE],
    ["agent_conversation_runtime_unavailable", "codex_app_server_credential_unavailable", "nobody is signed in", ONCE_USABLE],
  ])("words a %s Resume refused for the session's own login (%s), once, with no retry of it (#2662)",
    async (code, reasonCode, why, next) => {
      const f = refusedFor(code, reasonCode);
      const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
      expect(report).toMatchObject({ ok: false, recovery: { state: "refused", backendExecution: "refused",
        publication: "unchanged" }, error: { remoteCode: code, reasonCode } });
      expect(operations(f).filter((operation) => operation === "agent_conversation.recover")).toHaveLength(1);
      expect(runsCommandExitCode(report)).toBe(2);
      const text = formatRunsCommand(report);
      expect(text).toContain(why);
      expect(text).toContain(next(f));
      if (next === CHOOSE_AGAIN) {
        expect(text).toContain(`Switch account: dure runs switch-account ${f.entry.name} --account ACCOUNT --confirm-restart`);
      } else expect(text).not.toContain("switch-account");
      expect(text).not.toContain(reasonCode);
      // `dure hmux rehost <chat> --confirm-restart` prints the same refusal,
      // with no restart now to offer, and the switch on the backend chosen.
      const rehost = formatManagedRehostNamed(report.recovery, "build-box");
      expect(rehost).toContain(why);
      expect(rehost).toContain("Backend execution: refused. Binding publication: unchanged.");
      expect(rehost).not.toContain("Restart now");
      if (next === CHOOSE_AGAIN) {
        expect(rehost).toContain(`Switch account: dure runs switch-account ${f.entry.agentId} --account ACCOUNT ` +
          "--confirm-restart --backend build-box");
      } else expect(rehost).not.toContain("switch-account");
      expect(text).not.toContain("runtime changed since it was read");
      expect(text).not.toContain("sign in again");
      expect(text).not.toContain("Retry after checking status");
      expect(text).not.toContain("Resume again:");
    });

  it("words a Resume refused for a check of the session's account folder by that check and its fix (#2662)", async () => {
    const check = (reasonCode, reasonCheck) => chatFixture(() => {
      throw new BackendTransportError("backend_transport_remote_error", { details: {
        code: "agent_conversation_runtime_unavailable", reasonCode, reasonCheck } });
    });
    const resumed = async (f) => {
      const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
      return { report, text: formatRunsCommand(report) };
    };
    const LINKED = "The session's account can't be used on this backend: its sign-in is not a private file of " +
      "this user, a link for example, so remove the account and add it again. Nothing was restarted. " +
      "Once that account can be used again, run the same command again.";
    for (const reasonCode of ["managed_provider_credential_unavailable", "claude_conversation_credential_unavailable"]) {
      const { report, text } = await resumed(check(reasonCode, "provider_account_login_untrusted"));
      expect(report, reasonCode).toMatchObject({ ok: false, recovery: { state: "refused" } });
      expect(text, reasonCode).toContain(LINKED);
      expect(text, reasonCode).not.toContain(MISSING);
      expect(text, reasonCode).not.toContain("provider_account_login_untrusted");
    }
    // Only a login that can't be used names a check, and only one this
    // client words: any other reads as the code alone did.
    for (const [reasonCode, reasonCheck, why] of [
      ["managed_provider_credential_unavailable", "provider_account_login_v9", MISSING],
      ["managed_provider_credential_unavailable", "constructor", MISSING],
      ["codex_app_server_credential_unavailable", "provider_account_login_untrusted", "nobody is signed in"],
      ["managed_provider_credential_stale", "provider_account_login_untrusted", STALE],
    ]) {
      const { text } = await resumed(check(reasonCode, reasonCheck));
      expect(text, `${reasonCode} ${reasonCheck}`).toContain(why);
      expect(text, `${reasonCode} ${reasonCheck}`).not.toContain("a link for example");
    }
  });

  it.each(["agent_conversation_conflict", "agent_conversation_runtime_unavailable"])(
    "reads a %s Resume refused for a reason it doesn't know as it read before", async (code) => {
      const plain = refusedFor(code, undefined);
      const before = await collectRunsCommand({ ...plain, opts: { ...plain.opts, confirmRestart: true } });
      for (const reasonCode of ["agent_future_login_reason", "constructor"]) {
        const f = refusedFor(code, reasonCode);
        const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
        expect(report.error.reasonCode, reasonCode).toBe(reasonCode);
        expect(report.recovery.state, reasonCode).toBe("unknown");
        expect(report.error.message, reasonCode).toBe(before.error.message);
        expect(formatRunsCommand(report), reasonCode).not.toContain(reasonCode);
      }
    });

  it.each([
    ["names another Agent", (binding) => { binding.agentId = "agent-other"; }],
    ["has no interaction session", (binding) => { delete binding.interactionSessionId; }],
    ["has no runtime fence", (binding) => { delete binding.runtime; }],
  ])("does not offer recover for a Chat binding that %s", async (_case, change) => {
    const f = chatFixture();
    change(f.binding);
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: false, error: { code: "rehost_native_source_unavailable" } });
    expect(operations(f)).not.toContain("agent_conversation.recover");
  });

  it("refuses a recover answer for another conversation", async () => {
    const f = chatFixture((request) => ({ result: { schemaVersion: 1, binding: {
      ...request.body.expectedBinding, interactionSessionId: "interaction-other" } } }));
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: false, error: { code: "agent_conversation_recover_receipt_invalid" } });
  });
});

describe("Resume from a provider conversation ID", () => {
  const CONVERSATION = "019a4c2e-7d3b-7f00-9c11-conversation";
  const CONFLICT = "hmux_managed_conversation_writer_conflict";

  /** Receipts the backend returns for the exact resume request the CLI sends. */
  function conversationFixture({ apply = "succeeded", previewState = "applying", transport = "local",
    plannedConversation = CONVERSATION, plannedWorktree = { kind: "project_root" }, refusalDetail } = {}) {
    const planned = canonicalNativeReceipt(spawnRequest({ idempotencyKey: "resume-key-1", agentName: "claude-resume",
      providerId: "claude", worktree: plannedWorktree, interactionPreference: "native_cli",
      providerConversationRef: plannedConversation, promptDigest: null }));
    const plan = planned.plan;
    const launchInputs = { stage: "runtime_launch", agent_id: plan.agentId, workspace_id: plan.workspaceId,
      session_id: plan.launch.sessionId, runtime_kind_id: plan.launch.runtime.runtimeKindId,
      provider_id: "claude", provider_conversation_ref: plannedConversation, permission_mode: plan.request.permissionMode };
    const worktree = { stage: "worktree", attempt: 1, inputs: { stage: "worktree", workspace_id: plan.workspaceId,
      project_root_id: plan.authority.rootId, repository_id: plan.authority.repositoryId, policy: plan.request.worktree },
    evidence: { stage: "worktree", workspace_id: plan.workspaceId, disposition: "adopted_existing" } };
    const succeeded = { ...structuredClone(planned), state: "succeeded", lastSequence: 5, recovery: { kind: "none" },
      completed: [worktree, { stage: "runtime_launch", attempt: 1, inputs: launchInputs, evidence: {
        stage: "runtime_launch", launch_idempotency_key: `spawn-runtime:${plan.operationId}`, session: {
          sessionId: plan.launch.sessionId, workspaceId: plan.workspaceId, providerId: "claude",
          runnerPrincipal: "runner-principal-1", runnerInstance: "runner-instance-1", channelEpoch: "1",
          hostInstanceId: "host-instance-1", terminalEpoch: "terminal-epoch-1" } } }] };
    const refused = { ...structuredClone(planned), state: "retry_required", lastSequence: 4, completed: [worktree],
      recovery: { kind: "retry_required", stage: "runtime_launch", failed_attempt: 1, error_code: CONFLICT, inputs: launchInputs,
        ...(refusalDetail ? { error_detail: refusalDetail } : {}) } };
    const failed = { ...structuredClone(planned), state: "failed", recovery: { kind: "none" },
      terminalCode: "agent_spawn_discarded" };
    const receipts = { applying: planned, succeeded, refused, failed };
    // The project root, for a preview that asks for it as dure run's does.
    const presentationProject = { projectId: plan.authority.projectId, rootId: plan.authority.rootId,
      repositoryId: plan.authority.repositoryId, root: "/work/dure" };
    const requestBackend = vi.fn(async (_profile, request) => ({ result: { schemaVersion: 1,
      receipt: request.operation === "agent_spawn.preview" ? receipts[previewState] : receipts[apply],
      ...(request.body.includePresentationProject ? { presentationProject } : {}) } }));
    const backend = { profile: { id: "local", transport: { kind: transport },
      expected: { capabilities: ["agent_spawn.presentation_project.v1"] } } };
    const opts = { rest: ["resume"], conversation: CONVERSATION, provider: "claude", project: "dure",
      name: "claude-resume", idempotencyKey: "resume-key-1" };
    return { planned, requestBackend, backend, watch: async () => null, resolveBackend: async () => backend, opts,
      currentDirectory: () => "/work/dure" };
  }

  it.each([false, true])("announces a slow conversation preview just once across its retry (json %s)", async (json) => {
    vi.useFakeTimers();
    try {
      const f = conversationFixture();
      const errors = [];
      f.requestBackend.mockImplementationOnce(async () => {
        vi.advanceTimersByTime(15_000);
        throw new BackendTransportError("backend_transport_timeout");
      });
      const report = await collectRunsCommand({ ...f, opts: { ...f.opts, json }, errorOutput: (line) => errors.push(line) });
      expect(report.ok).toBe(true);
      expect(f.requestBackend).toHaveBeenCalledTimes(2);
      expect(errors.filter((line) => line.includes("Waiting"))).toEqual(json ? [] : ["Waiting for the backend to preview the Run..."]);
      expect(vi.getTimerCount()).toBe(0);
    } finally { vi.useRealTimers(); }
  });

  it("stops resume before planning if the project lookup times out", async () => {
    const f = conversationFixture();
    f.backend.profile.expected.capabilities.push("projects.list");
    f.requestBackend.mockRejectedValue(new BackendTransportError("backend_transport_timeout"));
    const report = await collectRunsCommand(f);
    expect(f.requestBackend).toHaveBeenCalledOnce();
    const [profile, request, options] = f.requestBackend.mock.calls[0];
    expect([request.operation, profile.deadlineMs, options.deadlineMs]).toEqual(["projects.list", 15_000, 15_000]);
    expect(report.error.code).toBe("backend_transport_timeout");
    expect(formatRunsCommand(report)).toContain("This command started nothing. Retry with the same --idempotency-key.");
    expect(runsCommandExitCode(report)).not.toBe(0);
  });

  it("previews a new terminal Agent on the exact conversation without launching it", async () => {
    const f = conversationFixture();
    const report = await collectRunsCommand(f);
    expect(report).toMatchObject({ ok: true, conversationResume: { state: "preview", agentId: f.planned.plan.agentId,
      conversationId: CONVERSATION, providerId: "claude", projectId: "dure", account: "default" } });
    expect(f.requestBackend.mock.calls.map((call) => call[1].operation)).toEqual(["agent_spawn.preview"]);
    expect(f.requestBackend.mock.calls[0][1].body).toEqual({ schemaVersion: 1, idempotencyKey: "resume-key-1",
      projectId: "dure", providerId: "claude", executionProfile: { kind: "provider_default" },
      interactionPreference: "native_cli", providerConversationRef: CONVERSATION, agentName: "claude-resume",
      worktree: { kind: "project_root" }, promptDigest: null });
    expect(report.conversationResume.continuation.apply).toEqual(["runs", "resume", "--conversation", CONVERSATION,
      "--provider", "claude", "--project", "dure", "--name", "claude-resume", "--account", "default",
      "--idempotency-key", "resume-key-1", "--confirm-restart", "--backend", "local", "--json"]);
    const text = formatRunsCommand(report);
    expect(text).toContain("Apply: dure runs resume --conversation");
    expect(text).toContain("never stops that session");
    // This backend is older than the lookup of a conversation's Agent.
    expect(text).toContain("This backend can't say whether an Agent has this conversation.");
    expect(text).toContain("dure runs switch-account AGENT --account ACCOUNT");
    expect(runsCommandExitCode(report)).toBe(0);
  });

  it("names the frozen subfolder in preview when the backend supports agent_spawn.start_folder.v1", async () => {
    const f = conversationFixture();
    f.backend.profile.expected.capabilities.push("agent_spawn.start_folder.v1");
    const baseRequest = f.requestBackend.getMockImplementation();
    const subfolder = "/work/dure/packages/app";
    f.requestBackend.mockImplementation(async (profile, request) => {
      const answered = await baseRequest(profile, request);
      if (request.operation === "agent_spawn.preview" && request.body.includeStartFolder) {
        answered.result.startFolder = subfolder;
      }
      return answered;
    });
    const report = await collectRunsCommand(f);
    expect(report.ok).toBe(true);
    expect(report.conversationResume.startFolder).toBe(subfolder);
    expect(f.requestBackend.mock.calls[0][1].body.includeStartFolder).toBe(true);
    expect(f.requestBackend.mock.calls[0][1].requiredCapabilities).toContain("agent_spawn.start_folder.v1");
    expect(formatRunsCommand(report)).toContain(`on this conversation in ${subfolder}, with account default.`);

    // When the backend resolves no subfolder (startFolder: null), preview names the root.
    f.requestBackend.mockImplementation(async (profile, request) => {
      const answered = await baseRequest(profile, request);
      if (request.operation === "agent_spawn.preview" && request.body.includeStartFolder) {
        answered.result.startFolder = null;
      }
      return answered;
    });
    const atRoot = await collectRunsCommand(f);
    expect(atRoot.ok).toBe(true);
    expect(atRoot.conversationResume.startFolder).toBeUndefined();
    expect(formatRunsCommand(atRoot)).toContain("on this conversation in the project's root folder, with account default.");
  });

  /** The same on a backend that names the Agents that have a conversation.
   * `unrecorded` are the Agents of the folder it starts in whose conversation
   * the backend never recorded, by what Hmux says of their session: its health
   * and the conversation it runs or ran. */
  function heldFixture(holders, { unrecorded = {}, elsewhere = [], running = [], answers = true, ...options } = {}) {
    const f = conversationFixture(options);
    f.backend.profile.expected.capabilities.push(CONVERSATION_RESOLVE_CAPABILITY);
    const spawn = f.requestBackend.getMockImplementation();
    const session = (agentId) => ({ sessionId: `session-of-${agentId}`, workspaceId: "workspace-1" });
    f.requestBackend.mockImplementation(async (profile, request) => {
      if (request.operation !== CONVERSATION_RESOLVE_CAPABILITY) return spawn(profile, request);
      return { result: { schemaVersion: 1, complete: true,
        agents: holders.map((agentId) => ({ agentId, session: null, ended: false })),
        ...(request.body.folder ? { unrecorded: { complete: true, agents: [
          ...Object.keys(unrecorded).map((agentId) => ({ agentId, session: session(agentId), inFolder: true })),
          ...elsewhere.map((agentId) => ({ agentId, session: session(agentId), inFolder: false }))] } } : {}) } };
    });
    const sessions = [...Object.entries(unrecorded).filter(([, state]) => state).map(([agentId, [health, conversation]]) =>
      ({ ...session(agentId), health, conversation })),
    ...running.map((sessionId) => ({ sessionId, workspaceId: "workspace-1", health: "healthy", conversation: "this" }))];
    const run = async () => answers ? { kind: "success", stdout: JSON.stringify({ schema: "hmux-conversation-sessions-v1",
      schemaVersion: 1, complete: true, sessions }) } : { kind: "timeout" };
    return { ...f, command: "hmux", run, operations: () => f.requestBackend.mock.calls.map((call) => call[1].operation) };
  }

  it("starts a new Agent when none has the conversation, and applies only while that is so", async () => {
    const f = heldFixture([]);
    const preview = await collectRunsCommand(f);
    expect(preview).toMatchObject({ ok: true, conversationResume: { state: "preview", agentLookup: "none" } });
    const { apply } = preview.conversationResume.continuation;
    expect(apply.slice(6, 8)).toEqual(["--agent", "none"]);
    expect(formatRunsCommand(preview)).not.toContain("can't say whether");
    const opts = parseRunsOptions(apply.slice(1));
    expect(await collectRunsCommand({ ...f, opts })).toMatchObject({ ok: true, conversationResume: { state: "completed" } });

    const taken = heldFixture(["lead"]);
    const refused = await collectRunsCommand({ ...taken, opts });
    expect(refused).toMatchObject({ ok: false, error: { code: "conversation_agent_changed" } });
    expect(formatRunsCommand(refused)).toContain(`dure runs resume --conversation ${CONVERSATION} --provider claude --agent lead`);
    expect(taken.operations()).not.toContain("agent_spawn.apply");

    // After a lost response the Agent it started has the conversation itself.
    const own = heldFixture([f.planned.plan.agentId], { previewState: "succeeded" });
    expect(await collectRunsCommand({ ...own, opts })).toMatchObject({ ok: true, conversationResume: { state: "completed" } });
  });

  it("refuses, and names, the ended Agents of the same folder whose conversation nobody knows", async () => {
    const f = heldFixture([], { unrecorded: { "lead-gone": ["stale_transport", "unknown"], "lead-old": ["exited", "unknown"],
      "lead-lost": null, "lead-running": ["healthy", "unknown"], "worker-1": ["exited", "another"] }, elsewhere: ["lead-elsewhere"] });
    for (const confirmRestart of [false, true]) {
      const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart } });
      expect(report).toMatchObject({ ok: false, error: { code: "conversation_agent_unrecorded" },
        conversationResume: { candidates: [{ agentId: "lead-gone" }, { agentId: "lead-old" }, { agentId: "lead-lost" }] } });
      const text = formatRunsCommand(report);
      expect(text).toContain(`dure runs resume --conversation ${CONVERSATION} --provider claude --agent lead-gone`);
      expect(text).toContain("Continue it only if you know that it ran this one; otherwise add --new-agent.");
      expect(text).toContain("Not checked: 2 other claude Agents whose conversation nothing recorded.");
      expect(runsCommandExitCode(report)).toBe(2);
    }
    const lookup = f.requestBackend.mock.calls.map(([, request]) => request).find(({ body }) => body.folder);
    expect(lookup.body.folder).toEqual({ projectId: "dure" });
    expect(f.operations()).not.toContain("agent_spawn.apply");
    // Someone who means a new one gets it.
    expect(await collectRunsCommand({ ...f, opts: { ...f.opts, newAgent: true, confirmRestart: true } }))
      .toMatchObject({ ok: true, conversationResume: { state: "completed" } });
  });

  it("only mentions such Agents elsewhere, and starts beside finished workers it knows ran something else", async () => {
    const workers = Object.fromEntries(Array.from({ length: 20 }, (_, index) => [`worker-${index}`, ["exited", "another"]]));
    const f = heldFixture([], { unrecorded: workers, elsewhere: ["lead-a", "lead-b"] });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: true, conversationResume: { state: "completed", notChecked: 2 } });
    expect(formatRunsCommand(report)).toContain("Not checked: 2 other claude Agents whose conversation nothing recorded.");
  });

  it("repeats a start by its retry key without taking its own Agent for another one", async () => {
    const f = conversationFixture();
    const own = heldFixture([f.planned.plan.agentId], { previewState: "succeeded" });
    const opts = { ...own.opts, confirmRestart: true };
    expect(await collectRunsCommand({ ...own, opts })).toMatchObject({ ok: true, conversationResume: { state: "completed" } });
    const taken = heldFixture(["lead"]);
    expect(await collectRunsCommand({ ...taken, opts })).toMatchObject({ ok: false, error: { code: "conversation_agent_changed" } });
    expect(taken.operations()).not.toContain("agent_spawn.apply");
  });

  it("on an older backend, names the Agent the app lists with the conversation, and otherwise says on stderr what it can't know", async () => {
    const errors = [];
    const f = conversationFixture();
    const agent = { id: "lead", name: "planner", provider: "claude", conversationId: CONVERSATION };
    const run = (agents, options = {}) => collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true, ...options },
      loadRegistry: () => ({ state: "available", agents }), errorOutput: (text) => errors.push(text) });
    expect(await run([agent])).toMatchObject({ ok: false, error: { code: "conversation_agent_changed" },
      conversationResume: { candidates: [{ agentId: "lead" }] } });
    expect(f.requestBackend.mock.calls.map(([, { operation }]) => operation)).not.toContain("agent_spawn.apply");
    errors.length = 0;
    expect(await run([{ ...agent, conversationId: "another" }])).toMatchObject({ ok: true });
    expect(errors).toEqual([expect.stringContaining("This backend can't say whether an Agent has this conversation.")]);
    errors.length = 0;
    expect(await run([agent], { newAgent: true })).toMatchObject({ ok: true });
    expect(errors.join()).not.toContain("This backend can't say");
  });

  it("starts another Agent beside the one that has the conversation only with --new-agent", async () => {
    const f = heldFixture(["lead"]);
    const opts = { ...f.opts, newAgent: true };
    const preview = await collectRunsCommand({ ...f, opts });
    expect(preview.conversationResume.continuation.apply).toContain("--new-agent");
    expect(await collectRunsCommand({ ...f, opts: { ...opts, confirmRestart: true } })).toMatchObject({ ok: true,
      conversationResume: { state: "completed", agentId: f.planned.plan.agentId } });
  });

  it("names the command that ends each Agent a new one took over from, and ends none itself (#3249)", async () => {
    const own = heldFixture([]).planned.plan.agentId;
    const next = async (records, { states = {}, ...options } = {}) => {
      const f = heldFixture([], options);
      const answer = f.requestBackend.getMockImplementation();
      f.requestBackend.mockImplementation(async (profile, request, limits) => {
        if (request.operation === CONVERSATION_RESOLVE_CAPABILITY) {
          expect(limits.deadlineMs).toBe(5_000);
          return { result: { schemaVersion: 1, complete: true, agents: Object.entries(records).map(([agentId, record]) =>
            ({ agentId, session: null, ended: false, ...record })) } };
        }
        if (request.operation === "agent_runtime.projection.inspect") {
          const { agentId } = request.body;
          return { result: states[agentId] ?? { schemaVersion: 1, state: "unmanaged", agentId } };
        }
        return answer(profile, request);
      });
      const report = await collectRunsCommand({ ...f, opts: { ...f.opts, newAgent: true, confirmRestart: true } });
      expect(report).toMatchObject({ ok: true, conversationResume: { state: "completed" } });
      expect(f.operations().filter((operation) => /stop|close|remove/u.test(operation))).toEqual([]);
      return { stops: report.conversationResume.continuation.stopEarlier,
        lines: formatRunsCommand(report).split("\n").filter((line) => line.startsWith("Next: ")) };
    };
    // By what Hmux here says of each session: only an ended one on this conversation counts.
    const said = { "agent-lead": ["exited", "this"], "agent-moved": ["exited", "another"], "agent-silent": ["exited", "unknown"],
      "agent-unknown": undefined };
    const terminal = (agentId) => ({ session: { sessionId: `session-of-${agentId}`, workspaceId: "workspace-1" } });
    const records = { ...Object.fromEntries(Object.keys(said).map((agentId) => [agentId, terminal(agentId)])),
      "agent-retired": { ended: true }, "agent-unmanaged": {}, [own]: terminal(own) };
    const stop = ["stop", "agent-lead", "--backend", "local"];
    expect(await next(records, { unrecorded: said })).toEqual({ stops: [stop], lines: ["Next: agent-lead still has this conversation " +
      "and is not ended. To end it and keep it for reading: dure stop agent-lead --backend local"] });
    // Hmux here doesn't answer, so the record may be older than what the Agent works on now.
    expect(await next(records, { unrecorded: said, answers: false })).toEqual({ stops: undefined, lines: [] });
    // A Chat keeps its conversation in the backend's own record.
    const chat = { ...fixture().runtime, receipt: { ...fixture().runtime.receipt, agentId: "agent-chat" } };
    chat.projectionContext = { ...chat.projectionContext, agent: { ...chat.projectionContext.agent, agentId: "agent-chat" } };
    const stopChat = ["stop", "agent-chat", "--backend", "local"];
    expect((await next({ "agent-chat": {} }, { states: { "agent-chat": chat } })).stops).toEqual([stopChat]);
    // A change that failed can be stopped; one under way refuses that.
    const changing = (stage) => ({ schemaVersion: 1, state: "transitioning", agentId: "agent-chat", operationId: "change-1", stage,
      journalRevision: 2, projectionContext: chat.projectionContext, targetInteractionProfile: "structured_protocol",
      targetExecutionProfile: { kind: "provider_default" } });
    expect((await next({ "agent-chat": {} }, { states: { "agent-chat": changing("repair_required") } })).stops).toEqual([stopChat]);
    expect((await next({ "agent-chat": {} }, { states: { "agent-chat": changing("admitted") } })).stops).toBeUndefined();
    // One Agent's failed read hides no other.
    expect((await next({ "agent-chat": {}, "agent-broken": {} }, { states: { "agent-chat": chat, "agent-broken": {} } })).stops)
      .toEqual([stopChat]);
    // Repeated after it succeeded: the Chat may be the one that works on it now.
    expect((await next({ "agent-chat": {} }, { states: { "agent-chat": chat }, previewState: "succeeded" })).stops).toBeUndefined();
  });

  it("starts the new Agent all the same when the look for the earlier one fails", async () => {
    const f = heldFixture(["agent-lead"]);
    const answer = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, request) => {
      if (request.operation === "agent_runtime.projection.inspect") throw new BackendTransportError("backend_transport_unavailable");
      return answer(profile, request);
    });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, newAgent: true, confirmRestart: true } });
    expect(report).toMatchObject({ ok: true, conversationResume: { state: "completed" } });
    expect(report.conversationResume.continuation).not.toHaveProperty("stopEarlier");
  });

  it("never starts a second session beside one that runs the conversation, unless it is its own", async () => {
    const f = heldFixture([], { running: ["session-9"] });
    for (const newAgent of [false, true]) {
      const report = await collectRunsCommand({ ...f, opts: { ...f.opts, newAgent, confirmRestart: true } });
      expect(report).toMatchObject({ ok: false, error: { code: "conversation_session_running" } });
      expect(report.error.message).toContain("session-9");
    }
    expect(f.operations()).not.toContain("agent_spawn.apply");
    // An earlier try started it and could not record its Agent: the retry does.
    const own = heldFixture([], { running: [f.planned.plan.launch.sessionId] });
    expect(await collectRunsCommand({ ...own, opts: { ...own.opts, confirmRestart: true } }))
      .toMatchObject({ ok: true, conversationResume: { state: "completed" } });
  });

  it("says on stderr and in the preview when Hmux here didn't answer", async () => {
    const errors = [];
    const f = heldFixture([], { answers: false });
    const preview = await collectRunsCommand({ ...f, errorOutput: (text) => errors.push(text) });
    expect(preview).toMatchObject({ ok: true, conversationResume: { agentLookup: "none" } });
    expect(preview.conversationResume.continuation.apply.slice(6, 8)).toEqual(["--agent", "none"]);
    expect(errors).toEqual([expect.stringContaining("Hmux on this computer didn't say which sessions run this conversation")]);
    expect(formatRunsCommand(preview)).toContain(errors[0]);
    errors.length = 0;
    expect(await collectRunsCommand({ ...f, opts: { ...f.opts, newAgent: true }, errorOutput: (text) => errors.push(text) }))
      .toMatchObject({ ok: true });
    expect(errors).toEqual([expect.stringContaining("so one may still run it")]);
  });

  it("starts the Agent asked for with --new-agent also when the lookup fails", async () => {
    const f = heldFixture([]);
    const answer = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, request) => {
      if (request.operation === CONVERSATION_RESOLVE_CAPABILITY) throw new BackendTransportError("backend_transport_unavailable");
      return answer(profile, request);
    });
    expect(await collectRunsCommand(f)).toMatchObject({ ok: false, error: { code: "backend_transport_unavailable" } });
    expect(await collectRunsCommand({ ...f, opts: { ...f.opts, newAgent: true, confirmRestart: true } }))
      .toMatchObject({ ok: true, conversationResume: { state: "completed" } });
  });

  it("takes --agent and --new-agent only with --conversation, and not both", async () => {
    expect(() => parseRunsOptions(["resume", "lead", "--new-agent"])).toThrow(expect.objectContaining({ code: "runs_request_invalid" }));
    expect(() => parseRunsOptions(["resume", "lead", "--agent", "lead"])).toThrow(expect.objectContaining({ code: "runs_request_invalid" }));
    const f = heldFixture([]);
    expect(await collectRunsCommand({ ...f, opts: { ...f.opts, newAgent: true, agent: "lead" } }))
      .toMatchObject({ ok: false, error: { code: "runs_request_invalid" } });
    // A backend that can't say never confirms what a newer one's preview found.
    const older = conversationFixture();
    expect(await collectRunsCommand({ ...older, opts: { ...older.opts, agent: "none", confirmRestart: true } }))
      .toMatchObject({ ok: false, error: { code: "conversation_agent_changed" } });
    expect(older.requestBackend).not.toHaveBeenCalled();
  });

  it("passes a given name on to the retry, and lets the retry key make up the same name again", async () => {
    const f = conversationFixture();
    f.backend.profile.expected = { capabilities: ["agent_spawn.agent_name_supplied.v1"] };
    // The backend records what the request says.
    f.planned.plan.request.agentNameSupplied = true;
    const named = await collectRunsCommand(f);
    expect(f.requestBackend.mock.calls[0][1].body).toMatchObject({ agentName: "claude-resume", agentNameSupplied: true });
    expect(named.conversationResume.continuation.apply).toContain("--name");

    delete f.planned.plan.request.agentNameSupplied;
    f.planned.plan.request.agentName = defaultAgentRunName("claude-resume", "resume-key-1");
    const { name: _name, ...unnamedOpts } = f.opts;
    const unnamed = await collectRunsCommand({ ...f, opts: unnamedOpts });
    expect(f.requestBackend.mock.calls[1][1].body).not.toHaveProperty("agentNameSupplied");
    expect(unnamed.conversationResume.continuation.apply).not.toContain("--name");
  });

  const displayName = "문서 (검토)";
  function namedResume({ previewState, rename } = {}) {
    const f = conversationFixture({ previewState });
    f.backend.profile.expected.capabilities.push("agent_name.v1");
    const answer = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, request) => {
      if (request.operation === "agent_name.set") return rename?.() ??
        { result: { schemaVersion: 1, name: displayName, changed: true } };
      const response = await answer(profile, request);
      if (request.operation === "agent_spawn.preview") f.planned.plan.request.agentName = request.body.agentName;
      response.result.receipt.plan.request.agentName = f.planned.plan.request.agentName;
      return response;
    });
    return { ...f, environment: {}, errorOutput: vi.fn(), opts: { ...f.opts, newAgent: true, name: displayName } };
  }

  it("keeps a display name in any language when resuming as a new Agent", async () => {
    const f = namedResume();
    const preview = await collectRunsCommand(f);
    expect(preview).toMatchObject({ ok: true, conversationResume: { agentName: displayName } });
    expect(operations(f)).toEqual(["agent_spawn.preview"]);
    expect(formatRunsCommand(preview)).toContain(`--name '${displayName}'`);
    const opts = parseRunsOptions(preview.conversationResume.continuation.apply.slice(1));
    const applied = await collectRunsCommand({ ...f, opts });
    expect(applied).toMatchObject({ ok: true, conversationResume: { state: "completed", agentName: displayName } });
    expect(operations(f)).toEqual(["agent_spawn.preview", "agent_spawn.preview", "agent_name.set", "agent_spawn.apply"]);
    const [first, second, naming] = f.requestBackend.mock.calls.map(([, request]) => request.body);
    expect(first.agentName).toMatch(/^claude-resume-[a-f0-9]+$/u);
    expect(second.agentName).toBe(first.agentName);
    expect(naming).toEqual({ schemaVersion: 1, agentId: f.planned.plan.agentId, name: displayName, initial: true });
  });

  it("reports the same name on first launch, pending registration and completed replay", async () => {
    const name = "  Re\ufeffview   " + "📚".repeat(54);
    const kept = "Re\ufeffview " + "📚".repeat(52);
    for (const [previewState, result] of [["applying", kept], ["applying", null], ["succeeded", null]]) {
      const f = namedResume({ previewState, rename: () => ({ result: { schemaVersion: 1, name: result, changed: result !== null } }) });
      const report = await collectRunsCommand({ ...f, opts: { ...f.opts, name, confirmRestart: true } });
      expect(report).toMatchObject({ ok: true, conversationResume: { agentName: kept } });
      expect(operations(f)).toEqual(previewState === "succeeded" ? ["agent_spawn.preview"]
        : ["agent_spawn.preview", "agent_name.set", "agent_spawn.apply"]);
    }
  });

  it("reports the original failure without naming a discarded Agent", async () => {
    const f = namedResume({ previewState: "failed" });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: false, error: { code: "agent_spawn_discarded" } });
    expect(operations(f)).toEqual(["agent_spawn.preview"]);
  });

  it.each(["agent_name_agent_not_found", "backend_request_invalid"])("does not launch if initial naming fails (%s)", async (code) => {
    const f = namedResume({ rename: () => {
      throw new BackendTransportError("backend_transport_remote_error", { details: { code } });
    } });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report.ok).toBe(false);
    expect(formatRunsCommand(report)).toContain("--name");
    expect(operations(f)).toEqual(["agent_spawn.preview", "agent_name.set"]);
  });

  it("keeps names starting with a dash as one option and binds a different name to a different handle", async () => {
    const f = namedResume();
    const first = await collectRunsCommand({ ...f, opts: { ...f.opts, name: "--test" } });
    expect(parseRunsOptions(first.conversationResume.continuation.apply.slice(1)).name).toBe("--test");
    await collectRunsCommand(f);
    const [one, two] = f.requestBackend.mock.calls.map(([, request]) => request.body);
    expect(one.agentName).not.toBe(two.agentName);
  });

  it.each(["  ", "a\nb", "a\u001bb"])("refuses an empty or unsafe --name before preview (%j)", async (name) => {
    const f = namedResume();
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, name } });
    expect(report.ok).toBe(false);
    expect(report.error.message).toContain("--name");
    expect(operations(f)).toEqual([]);
  });

  it("explains --name on a backend without display names before planning", async () => {
    const f = conversationFixture();
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, name: displayName, newAgent: true } });
    expect(report.ok).toBe(false);
    expect(formatRunsCommand(report)).toContain("--name");
    expect(report.error.message).toContain("1 to 64 lowercase");
    expect(operations(f)).toEqual([]);
  });

  it("confirmed resume applies that plan once and prints the new Agent and Session", async () => {
    const f = conversationFixture();
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: true, conversationResume: { state: "completed", execution: "completed",
      agentId: f.planned.plan.agentId, sessionId: f.planned.plan.launch.sessionId } });
    expect(f.requestBackend.mock.calls.map((call) => call[1].operation)).toEqual(["agent_spawn.preview", "agent_spawn.apply"]);
    expect(f.requestBackend.mock.calls[1][1].body).toEqual({ schemaVersion: 1, operationId: f.planned.operationId,
      planToken: f.planned.plan.planToken, expectedLastSequence: f.planned.lastSequence, prompt: null });
    const text = formatRunsCommand(report);
    expect(text).toContain(`Agent: ${f.planned.plan.request.agentName} in project`);
    // Short IDs (#2924); --json keeps the whole ones.
    expect(f.planned.plan.agentId).toBe("agent-0123456789abcdef0123456789abcdef");
    expect(text).toContain("Session: 01234567\nOpen: dure runs open 01234567 --space <space-id>");
    expect(text).not.toMatch(/0123456789abcdef/u);
    expect(runsCommandExitCode(report)).toBe(0);
  });

  it("says that the new Agent it started waits on a person (#4102)", async () => {
    const f = conversationFixture();
    const { agentId } = f.planned.plan;
    const watch = vi.fn(async () => ({ on: "terminal", agentId, sessionId: "session-2", workspaceId: "workspace-1" }));
    const report = await collectRunsCommand({ ...f, watch, opts: { ...f.opts, confirmRestart: true } });
    expect(watch).toHaveBeenCalledWith(expect.objectContaining({ agentId, providerId: "claude" }));
    expect(report).toMatchObject({ ok: true, conversationResume: { state: "completed" }, startWait: { on: "terminal" } });
    expect(formatRunsCommand(report)).toContain("Something in the agent's terminal needs a person.");
    expect(runsCommandExitCode(report)).toBe(0);
  });

  it("reports a replayed successful plan without launching again", async () => {
    const f = conversationFixture({ previewState: "succeeded" });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report.conversationResume.state).toBe("completed");
    expect(f.requestBackend).toHaveBeenCalledOnce();
  });

  /** The running app, answering background Run registration as it does for dure run. */
  const APP = { port: 42, token: "fixture", capabilities: ["agent.run_background_v1"] };
  function appRegistration() {
    const bodies = [];
    const fetchImpl = vi.fn(async (_url, init) => {
      const body = JSON.parse(init.body);
      bodies.push(body);
      return new Response(JSON.stringify({ ok: true, agent: { agentId: body.agentId, sessionId: body.sessionId } }));
    });
    return { bodies, register: (args) => registerAgentRunInBackground({ ...args, fetchImpl }) };
  }

  it("lists the new Agent in the running app on the conversation it resumed, as dure run does", async () => {
    const f = conversationFixture();
    const app = appRegistration();
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true }, descriptor: APP,
      register: app.register });
    const { agentId, launch: { sessionId } } = f.planned.plan;
    expect(report).toMatchObject({ ok: true, conversationResume: { state: "completed",
      registration: { state: "registered", agentId, sessionId } } });
    expect(f.requestBackend.mock.calls[0][1].body).toMatchObject({ includePresentationProject: true });
    // Registered by the project's root and the conversation, the app's record
    // of an exited Agent on it says where it continues (#1371).
    expect(app.bodies).toEqual([expect.objectContaining({ agentId, sessionId, projectPath: "/work/dure",
      providerConversationRef: CONVERSATION })]);
    expect(app.bodies[0]).not.toHaveProperty("spaceId");
    expect(formatRunsCommand(report)).not.toContain("Registration");
    expect(runsCommandExitCode(report)).toBe(0);
  });

  it("lists a replayed successful plan too, so the Apply retry after a lost response reaches the app", async () => {
    const f = conversationFixture({ previewState: "succeeded" });
    const app = appRegistration();
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true }, descriptor: APP,
      register: app.register });
    expect(report.conversationResume.registration).toMatchObject({ state: "registered" });
    expect(app.bodies).toHaveLength(1);
    expect(f.requestBackend).toHaveBeenCalledOnce();
  });

  it("reports an app that did not list the started Agent, and still completes", async () => {
    const f = conversationFixture();
    const fetchImpl = vi.fn(async () => new Response(JSON.stringify({ ok: false,
      error: { code: "run_background_registration_failed", message: "not ready" } })));
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true }, descriptor: APP,
      register: (args) => registerAgentRunInBackground({ ...args, fetchImpl }) });
    expect(report).toMatchObject({ ok: true, conversationResume: { state: "completed",
      registration: { state: "failed", error: { code: "run_background_registration_failed" } } } });
    const text = formatRunsCommand(report);
    expect(text).toContain("Registration: failed (run_background_registration_failed)");
    // Short IDs (#2924); --json keeps the whole ones.
    expect(f.planned.plan.agentId).toBe("agent-0123456789abcdef0123456789abcdef");
    expect(text).toContain("Session: 01234567\nOpen: dure runs open 01234567 --space <space-id>");
    expect(text).not.toMatch(/0123456789abcdef/u);
    expect(runsCommandExitCode(report)).toBe(0);
  });

  it("registers nothing for a preview, a refused start or an SSH backend", async () => {
    const preview = conversationFixture();
    const previewApp = appRegistration();
    const previewed = await collectRunsCommand({ ...preview, descriptor: APP, register: previewApp.register });
    expect(previewed.conversationResume).not.toHaveProperty("registration");
    const refused = conversationFixture({ apply: "refused" });
    const refusedApp = appRegistration();
    await collectRunsCommand({ ...refused, opts: { ...refused.opts, confirmRestart: true }, descriptor: APP,
      register: refusedApp.register });
    const remote = conversationFixture({ transport: "ssh" });
    const remoteApp = appRegistration();
    const remoteReport = await collectRunsCommand({ ...remote, opts: { ...remote.opts, confirmRestart: true },
      descriptor: APP, register: remoteApp.register });
    expect(remoteReport.conversationResume.state).toBe("completed");
    expect(remote.requestBackend.mock.calls[0][1].body).not.toHaveProperty("includePresentationProject");
    expect([...previewApp.bodies, ...refusedApp.bodies, ...remoteApp.bodies]).toEqual([]);
  });

  it("refuses a conversation another session holds and keeps the same Apply as the retry", async () => {
    const f = conversationFixture({ apply: "refused" });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: false, error: { code: CONFLICT },
      conversationResume: { state: "refused", execution: "refused" } });
    expect(report.conversationResume.error.message).toContain("left running");
    const text = formatRunsCommand(report);
    expect(text).toContain("Retry: dure runs resume --conversation");
    expect(text).toContain("--idempotency-key resume-key-1");
    expect(runsCommandExitCode(report)).toBe(2);
  });

  it("names the Agent whose switch holds the conversation until its old session stops", async () => {
    const f = conversationFixture({ apply: "refused", refusalDetail: "hmux_managed_launch_failed: " +
      `${CONFLICT}: provider claude conversation is held for the runtime switch of agent-switching, which waits ` +
      "for its old session workspace-a/session-a to stop before it starts workspace-b/runtime-native-b" });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report).toMatchObject({ ok: false, error: { code: CONFLICT },
      conversationResume: { state: "refused", execution: "refused" } });
    expect(report.conversationResume.error.message).toBe("Agent agent-switching is moving this conversation to " +
      "a new session and waits for its old session to stop, so nothing started. Once its switch has finished " +
      "(dure runtime get agent-switching), continue the conversation with that Agent.");
    expect(runsCommandExitCode(report)).toBe(2);
    const stopped = conversationFixture({ apply: "refused", refusalDetail: "hmux_managed_launch_failed: " +
      `${CONFLICT}: provider claude conversation is held for the runtime switch of agent-switching, whose old ` +
      "session workspace-a/session-a has stopped; it starts workspace-b/runtime-native-b next" });
    const next = await collectRunsCommand({ ...stopped, opts: { ...stopped.opts, confirmRestart: true } });
    expect(next.conversationResume.error.message).toBe("Agent agent-switching is moving this conversation to " +
      "a new session, which starts next, so nothing started. Once its switch has finished " +
      "(dure runtime get agent-switching), continue the conversation with that Agent.");
  });

  /** A session that took the conversation after the preview (#2883). The
   * lookups before the Apply find none. Once the Apply was sent, a lookup
   * finds the recorded `agents`, and Hmux here the healthy `sessions` that run
   * it, each with the Agents bound to it; `error` fails that lookup instead,
   * and Hmux here does not answer it unless `hmux`. */
  function takenAfterPreview({ agents = [], sessions = {}, error, hmux = true, refusalDetail } = {}) {
    const f = heldFixture([], { apply: "refused", refusalDetail });
    f.backend.profile.expected.capabilities.push(NATIVE_SESSION_RESOLVE_CAPABILITY);
    const before = f.requestBackend.getMockImplementation();
    const applied = () => f.operations().includes("agent_spawn.apply");
    f.requestBackend.mockImplementation(async (profile, request) => {
      if (applied() && request.operation === CONVERSATION_RESOLVE_CAPABILITY) {
        if (error) throw error;
        return { result: { schemaVersion: 1, complete: true,
          agents: agents.map((agentId) => ({ agentId, session: null, ended: false })) } };
      }
      if (request.operation === NATIVE_SESSION_RESOLVE_CAPABILITY) {
        return { result: { schemaVersion: 1, sessionId: request.body.sessionId, workspaceId: null, complete: true,
          agents: (sessions[request.body.sessionId] ?? []).map((agentId) =>
            ({ agentId, workspaceId: "workspace-1", bindingGeneration: 1 })) } };
      }
      return before(profile, request);
    });
    const run = f.run;
    f.run = async (...args) => !applied() || error ? run(...args) : hmux ? { kind: "success", stdout: JSON.stringify({
      schema: "hmux-conversation-sessions-v1", schemaVersion: 1, complete: true,
      sessions: Object.keys(sessions).map((sessionId) =>
        ({ sessionId, workspaceId: "workspace-1", health: "healthy", conversation: "this" })) }) } : { kind: "timeout" };
    return f;
  }

  /** The Apply the preview names, sent once. */
  async function applyAfterPreview(f, extra = {}) {
    const preview = await collectRunsCommand(f);
    expect(preview.conversationResume).toMatchObject({ state: "preview", agentLookup: extra.newAgent ? "not_asked" : "none" });
    const opts = parseRunsOptions(preview.conversationResume.continuation.apply.slice(1));
    const report = await collectRunsCommand({ ...f, opts: { ...opts, ...extra } });
    expect(f.operations().filter((operation) => operation === "agent_spawn.apply")).toHaveLength(1);
    return report;
  }

  it("names the one Agent that took the conversation after the preview, with one Apply (#2883)", async () => {
    const f = takenAfterPreview({ agents: ["lead"], sessions: { "session-lead": ["lead"] } });
    const report = await applyAfterPreview(f);
    expect(report).toMatchObject({ ok: false, error: { code: CONFLICT }, conversationResume: { state: "refused",
      execution: "refused", runningAgentId: "lead" } });
    expect(report.conversationResume).not.toHaveProperty("candidates");
    expect(report.conversationResume.error.message).toBe("Agent lead runs this conversation now, so nothing " +
      "started and its session was left running. Open that Agent, below, to continue the conversation there, or " +
      "run this Apply again after it exits.");
    const text = formatRunsCommand(report);
    // It runs, so it is opened: a resume would only say so, or move it to the Apply's account.
    expect(text).toContain("Open: dure runs open lead --backend local --space <space-id>");
    expect(text).not.toContain("--agent lead");
    expect(text).toContain("Retry: dure runs resume --conversation");
    expect(runsCommandExitCode(report)).toBe(2);
  });

  it.each([
    ["nothing runs it", {}],
    ["two sessions run it", { agents: ["lead", "worker"], sessions: { "session-lead": ["lead"], "session-worker": ["worker"] } }],
    ["one session with two Agents runs it", { agents: ["lead", "worker"], sessions: { "session-shared": ["lead", "worker"] } }],
    ["a session with no Agent runs it", { sessions: { "session-unbound": [] } }],
    ["the lookup fails", { error: new BackendTransportError("backend_transport_unavailable") }],
    ["Hmux here does not answer", { agents: ["lead"], sessions: { "session-lead": ["lead"] }, hmux: false }],
  ])("names nobody when %s after a late refusal, and keeps the safe guidance (#2883)", async (_label, later) => {
    const f = takenAfterPreview(later);
    const report = await applyAfterPreview(f);
    expect(report).toMatchObject({ ok: false, error: { code: CONFLICT },
      conversationResume: { state: "refused", execution: "refused" } });
    expect(report.conversationResume).not.toHaveProperty("runningAgentId");
    expect(report.conversationResume.error.message).toContain("Continue it with its own Agent (dure ls)");
    expect(formatRunsCommand(report)).not.toContain("dure runs open");
  });

  it("never names this Run's own Agent after a late refusal (#2883)", async () => {
    const agents = [];
    const sessions = {};
    const f = takenAfterPreview({ agents, sessions });
    agents.push(f.planned.plan.agentId);
    sessions["session-own"] = [f.planned.plan.agentId];
    const report = await applyAfterPreview(f);
    expect(report.conversationResume).not.toHaveProperty("runningAgentId");
    expect(report.conversationResume.error.message).toContain("Continue it with its own Agent (dure ls)");
  });

  it("keeps the switch's guidance first after a late refusal, and looks no further (#2883)", async () => {
    const f = takenAfterPreview({ agents: ["lead"], sessions: { "session-lead": ["lead"] }, refusalDetail:
      `hmux_managed_launch_failed: ${CONFLICT}: provider claude conversation is held for the runtime switch of ` +
      "agent-switching, which waits for its old session workspace-a/session-a to stop" });
    const report = await applyAfterPreview(f);
    expect(report.conversationResume).not.toHaveProperty("runningAgentId");
    expect(report.conversationResume.error.message).toMatch(/^Agent agent-switching is moving this conversation/);
    const sent = f.operations();
    expect(sent.slice(sent.indexOf("agent_spawn.apply"))).not.toContain(CONVERSATION_RESOLVE_CAPABILITY);
  });

  it("keeps an explicit request for a new Agent as it was after a late refusal (#2883)", async () => {
    const f = takenAfterPreview({ agents: ["lead"], sessions: { "session-lead": ["lead"] } });
    const report = await applyAfterPreview({ ...f, opts: { ...f.opts, newAgent: true } }, { newAgent: true });
    expect(report.conversationResume).not.toHaveProperty("runningAgentId");
    expect(report.conversationResume.error.message).toContain("Continue it with its own Agent (dure ls)");
    const sent = f.operations();
    expect(sent.slice(sent.indexOf("agent_spawn.apply"))).not.toContain(CONVERSATION_RESOLVE_CAPABILITY);
  });

  it("never applies a plan the backend did not bind to the requested conversation", async () => {
    const f = conversationFixture({ plannedConversation: "another-conversation" });
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, confirmRestart: true } });
    expect(report.ok).toBe(false);
    expect(f.requestBackend.mock.calls.map((call) => call[1].operation)).toEqual(["agent_spawn.preview"]);
  });

  it("selects the project from the current directory on a local backend only", async () => {
    const local = conversationFixture();
    const { project: _project, ...withoutProject } = local.opts;
    await collectRunsCommand({ ...local, opts: withoutProject });
    expect(local.requestBackend.mock.calls[0][1].body).toMatchObject({ projectPath: "/work/dure" });
    expect(local.requestBackend.mock.calls[0][1].body.projectId).toBeUndefined();
    const remote = conversationFixture({ transport: "ssh" });
    const refused = await collectRunsCommand({ ...remote, opts: withoutProject });
    expect(refused).toMatchObject({ ok: false, error: { code: "runs_request_invalid" } });
    expect(remote.requestBackend).not.toHaveBeenCalled();
  });

  const WORKTREE = "/work/dure/.worktrees/worker";
  const CHECKOUT = { kind: "existing_checkout", branch: "agent/worker", base_commit_sha: "a".repeat(40),
    instance: { schemaVersion: 1, canonicalPath: WORKTREE, gitCommonDir: "/work/dure/.git",
      gitDir: "/work/dure/.git/worktrees/worker", instanceToken: `dwt1_${"a".repeat(32)}` } };

  it("runs in the worktree --worktree names, which also selects the project, and keeps it in the Apply", async () => {
    const f = conversationFixture({ plannedWorktree: CHECKOUT });
    const { project: _project, ...withoutProject } = f.opts;
    const report = await collectRunsCommand({ ...f, opts: { ...withoutProject, worktree: ".worktrees/worker" } });
    expect(report).toMatchObject({ ok: true, conversationResume: { state: "preview", projectId: "dure", worktreePath: WORKTREE } });
    const [, previewRequest] = f.requestBackend.mock.calls[0];
    expect(previewRequest.body).toMatchObject({ projectPath: WORKTREE,
      worktree: { kind: "existing_checkout_path", path: WORKTREE } });
    expect(previewRequest.body.projectId).toBeUndefined();
    expect(previewRequest.requiredCapabilities).toContain("agent_spawn.existing_checkout_path.v1");
    const apply = report.conversationResume.continuation.apply;
    expect(apply.slice(0, 11)).toEqual(["runs", "resume", "--conversation", CONVERSATION,
      "--provider", "claude", "--project", "dure", "--worktree", WORKTREE, "--name"]);
    const text = formatRunsCommand(report);
    expect(text).toContain(`in project dure, worktree ${WORKTREE}`);
    expect(text).toContain(`on this conversation in the worktree ${WORKTREE}, with account default`);

    // The printed Apply sends the same selection by project ID.
    await collectRunsCommand({ ...f, opts: parseRunsOptions(apply.slice(1)) });
    expect(f.requestBackend.mock.calls[1][1].body).toMatchObject({ projectId: "dure",
      worktree: { kind: "existing_checkout_path", path: WORKTREE } });
  });

  it("passes an SSH backend's absolute --worktree through for that host to resolve", async () => {
    const f = conversationFixture({ transport: "ssh", plannedWorktree: CHECKOUT });
    const { project: _project, ...withoutProject } = f.opts;
    await collectRunsCommand({ ...f, opts: { ...withoutProject, worktree: "/srv/dure/.worktrees/worker" } });
    expect(f.requestBackend.mock.calls[0][1].body).toMatchObject({ projectPath: "/srv/dure/.worktrees/worker",
      worktree: { kind: "existing_checkout_path", path: "/srv/dure/.worktrees/worker" } });
  });

  it.each([
    { provider: undefined }, { rest: ["resume", "worker"] }, { rest: ["show"] }, { cwd: "/work" },
    { path: "/work", project: "dure" }, { space: "desk" }, { conversation: "bad conversation" },
    { worktree: "" }, { worktree: "/work/dure/.worktrees/worker", path: "/work/dure", project: undefined },
  ])("refuses an incomplete or mixed request before contacting the backend: %j", async (change) => {
    const f = conversationFixture();
    const report = await collectRunsCommand({ ...f, opts: { ...f.opts, ...change } });
    expect(report.ok).toBe(false);
    expect(report.error.code).toBe("runs_request_invalid");
    expect(f.requestBackend).not.toHaveBeenCalled();
  });

  it("keeps resume of an existing Agent in its own workspace", () => {
    expect(parseRunsOptions(["resume", "--conversation", CONVERSATION, "--provider", "claude", "--project", "dure"]))
      .toMatchObject({ conversation: CONVERSATION, provider: "claude", project: "dure", rest: ["resume"] });
    expect(() => parseRunsOptions(["resume", "worker", "--project", "dure"]))
      .toThrow(expect.objectContaining({ code: "conversation_project_move_unsupported" }));
  });

  it.each([{ provider: "claude" }, { worktree: "/work/dure/.worktrees/worker" }])(
    "refuses conversation options on other Run actions: %j", async (option) => {
      const f = fixture();
      const report = await collectRunsCommand({ ...f, opts: { ...f.opts, ...option } });
      expect(report).toMatchObject({ ok: false, error: { code: "runs_request_invalid" } });
      expect(f.requestBackend).not.toHaveBeenCalled();
    });
});

describe("dure runs show prints the agent's manager", () => {
  /** A backend that keeps manager links and answers this link for the Run's
   * Agent, or `answer` as the whole `agent_manager.links` result. */
  function managed({ link, answer, registry } = {}) {
    const f = fixture();
    f.backend.profile.expected = { capabilities: [AGENT_MANAGER_CAPABILITY] };
    const others = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, request) => request.operation === "agent_manager.links"
      ? { result: answer ?? { schemaVersion: 1, unread: [],
        links: link ? [{ agentId: request.body.agentIds[0], ...link }] : [] } }
      : others(profile, request));
    return { ...f, loadRegistry: () => registry ?? { state: "absent", agents: [] } };
  }
  const linkRequests = (f) => f.requestBackend.mock.calls.map(([, request]) => request)
    .filter((request) => request.operation === "agent_manager.links");

  it("reads the backend's link and names the agent a person put it under as the app's Agent list does", async () => {
    const lead = { id: "agent-lead", name: "batch-lead", displayName: "batch-lead", project: "app" };
    const f = managed({ link: { managerChoice: { agentId: "agent-lead" } },
      registry: { state: "available", agents: [lead] } });
    const report = await collectRunsCommand(f);
    expect(linkRequests(f)).toEqual([{ requestId: expect.any(String), operation: "agent_manager.links",
      requiredCapabilities: [AGENT_MANAGER_CAPABILITY], body: { schemaVersion: 1, agentIds: [f.entry.agentId] } }]);
    expect(report).toMatchObject({ ok: true, managerLink: { managerChoice: { agentId: "agent-lead" } },
      manager: { agentId: "agent-lead", selector: "batch-lead" } });
    expect(formatRunsCommand(report).split("\n")).toContain("Manager: batch-lead, where a person put it");
  });

  it.each([
    ["the top level a person chose over its Run parent",
      { managerChoice: { topLevel: true }, runParent: { agentId: "agent-lead" } },
      null, "Manager: none; a person put it at the top level"],
    ["the Agent bound to the Session its Run recorded",
      { runParent: { sessionId: "session-lead", workspaceId: "workspace-1", leadAgentId: "agent-lead" } },
      { agentId: "agent-lead" }, "Manager: agent-lead, the parent its Run recorded"],
    ["the plain shell its Run started from, after Move back",
      { managerChoice: { runParent: true }, runParent: { sessionId: "session-shell", workspaceId: "workspace-1" } },
      { sessionId: "session-shell", workspaceId: "workspace-1" },
      "Manager: the shell in Session session-shell --workspace workspace-1"],
    ["the plain shell by the beginnings that read and send take (#2924)",
      { managerChoice: { runParent: true }, runParent: { sessionId: `session-${"12345678".repeat(4)}`,
        workspaceId: `workspace-${"5e5e5e01".repeat(4)}` } },
      { sessionId: `session-${"12345678".repeat(4)}`, workspaceId: `workspace-${"5e5e5e01".repeat(4)}` },
      "Manager: the shell in Session 12345678 --workspace 5e5e5e01"],
    ["the plain shell whose Session shares 8 characters with the Agent's own, as the lines beside it tell them apart",
      { managerChoice: { runParent: true }, runParent: { sessionId: `session-01234567${"f".repeat(24)}`,
        workspaceId: `workspace-${"5e5e5e01".repeat(4)}` } },
      { sessionId: `session-01234567${"f".repeat(24)}`, workspaceId: `workspace-${"5e5e5e01".repeat(4)}` },
      "Manager: the shell in Session 01234567f --workspace 5e5e5e01"],
    ["nobody, when the backend records nothing", undefined, null, "Manager: none"],
  ])("prints %s", async (_case, link, manager, line) => {
    const report = await collectRunsCommand(managed({ link }));
    expect(report).toMatchObject({ ok: true, managerLink: link ?? {}, manager });
    expect(formatRunsCommand(report).split("\n")).toContain(line);
  });

  it("puts what this computer records of a server's agent over the server's own word", async () => {
    const f = managed({ link: { managerChoice: { topLevel: true }, runParent: { agentId: "agent-there" } } });
    Object.assign(f.backend.profile, { id: "build-box", transport: { kind: "ssh" } });
    const here = { profile: { id: "local", transport: { kind: "local" },
      expected: { capabilities: [AGENT_MANAGER_CAPABILITY, AGENT_MANAGER_SERVERS_CAPABILITY] } } };
    const server = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, request) => profile === here.profile
      ? { result: { schemaVersion: 1, unread: [],
        links: [{ agentId: request.body.agentIds[0], managerChoice: { agentId: "agent-lead" } }] } }
      : server(profile, request));
    const report = await collectRunsCommand({ ...f, resolveAppBackend: async () => here });
    expect(linkRequests(f).map(({ body }) => body.profileId)).toEqual([undefined, "build-box"]);
    expect(report).toMatchObject({ ok: true, manager: { agentId: "agent-lead" },
      managerLink: { managerChoice: { agentId: "agent-lead" }, runParent: { agentId: "agent-there" } } });
  });

  it("prints no manager when the backend can't read the Run record now or predates manager links", async () => {
    const unread = managed({ answer: { schemaVersion: 1, links: [], unread: [fixture().entry.agentId] } });
    const report = await collectRunsCommand(unread);
    expect(report.ok).toBe(true);
    expect(report).not.toHaveProperty("managerLink");
    expect(formatRunsCommand(report)).not.toContain("Manager:");

    const older = fixture();
    const shown = await collectRunsCommand(older);
    expect(shown).not.toHaveProperty("managerLink");
    expect(linkRequests(older)).toEqual([]);
  });

  it("costs only the manager line when the link can't be read or is not the one asked for", async () => {
    const failing = managed();
    const others = failing.requestBackend.getMockImplementation();
    failing.requestBackend.mockImplementation(async (profile, request) => {
      if (request.operation === "agent_manager.links") {
        throw new BackendTransportError("backend_transport_remote_error",
          { details: { code: "agent_manager_unavailable" } });
      }
      return others(profile, request);
    });
    const unavailable = await collectRunsCommand(failing);
    expect(unavailable).toMatchObject({ ok: true, runtime: failing.runtime,
      managerLinkError: { code: "backend_transport_remote_error", remoteCode: "agent_manager_unavailable" } });
    expect(unavailable).not.toHaveProperty("manager");
    expect(formatRunsCommand(unavailable).split("\n")).toContain("Manager: not read now (agent_manager_unavailable)");

    for (const answer of [
      { schemaVersion: 1, links: [{ agentId: "agent-other", managerChoice: { topLevel: true } }], unread: [] },
      { schemaVersion: 1, links: [{ agentId: fixture().entry.agentId }], unread: [] },
      { schemaVersion: 1, links: [{ agentId: fixture().entry.agentId, managerChoice: { agentId: "" } }], unread: [] },
      { schemaVersion: 2, links: [], unread: [] },
    ]) {
      const report = await collectRunsCommand(managed({ answer }));
      expect(report, JSON.stringify(answer)).toMatchObject({ ok: true,
        managerLinkError: { code: "agent_manager_response_invalid" } });
      expect(formatRunsCommand(report)).toContain("Manager: not read now (agent_manager_response_invalid)");
    }
  });
});

it.each(["applying", "unavailable", "future"])("keeps %s out of candidate, send and wait labels", async (state) => {
  const f = fixture();
  f.runtime.pendingNativeRehost = { state, operationId: "held-1" };
  const report = await collectRunsCommand(f);
  expect(report.ok).toBe(true);
  expect(runtimeStateLabel(report.runtime)).toBe("stable");
  if (state === "future") expect(report.runtime.pendingNativeRehost).toEqual({ state: "unavailable" });
});

it("keeps a Chat selection readable even with a future restart state", async () => {
  const f = fixture();
  const binding = succeededStructuredReceipt().completed.find((step) => step.stage === "structured_launch").evidence.binding;
  f.runtime.receipt.authority = { interactionProfile: "structured_protocol", binding };
  f.runtime.pendingNativeRehost = { state: "future" };
  const report = await collectRunsCommand(f);
  expect(report.ok).toBe(true);
  expect(report.runtime.pendingNativeRehost).toEqual({ state: "unavailable" });
  expect(report.continuation).toBeUndefined();
});

it("shows the current provider's continuation after moving from Codebuff to Codex", async () => {
  const f = fixture();
  f.entry.providerId = f.receipt.plan.request.providerId = "codebuff";
  f.runtime.receipt.providerId = f.runtime.projectionContext.agent.providerId = "codex";
  f.runtime.pendingNativeRehost = { state: "applying", operationId: "held-1" };
  const report = await collectRunsCommand(f);
  expect(report).toMatchObject({ ok: true, run: { providerId: "codebuff" }, runtime: { receipt: { providerId: "codex" } } });
  expect(report.resumeRefusal).toBeUndefined();
  expect(report.continuation.finish).toContain("held-1");
  expect(formatRunsCommand(report)).toContain("Finish: dure hmux rehost finish");
  expect(formatRunsCommand(report)).not.toContain("Codebuff shut down");
});

it("finishes on the execution host and only prints Finish for an applying restart", async () => {
  const f = fixture();
  f.backend.profile = { id: "remote-build", transport: { kind: "ssh" } };
  f.runtime.pendingNativeRehost = { state: "applying", operationId: "held-1" };
  const report = await collectRunsCommand(f);
  const source = f.runtime.receipt.authority.authority;
  const line = formatRunsCommand(report).split("\n").find((one) => one.startsWith("Finish"));
  expect(line).toBe(`Finish on the execution host: dure hmux rehost finish ${f.entry.agentId} ` +
    `--from-session ${source.binding.sessionId} --workspace ${source.runtimeWorkspaceId} ` +
    "--operation-id held-1 --confirm-restart --json");
  expect(report.continuation.onExecutionHost).toBe(true);
  const unavailable = formatRunsCommand({ ...report,
    runtime: { ...report.runtime, pendingNativeRehost: { state: "unavailable" } } });
  expect(unavailable).toContain("Restart status unavailable");
  expect(unavailable).not.toContain("Finish");
  expect(unavailable).toContain("Recover:");
});

it.each(["handover", "compact"])("requests %s by name or ID without a confirmation round trip", async (action) => {
  const operation = "agent_runtime.reduce_context.v1";
  for (const byName of [true, false]) {
    const f = fixture();
    f.backend.profile.expected = { capabilities: [operation] };
    const agentId = f.entry.agentId;
    const opts = parseRunsOptions([action, byName ? f.entry.name : agentId, "--json"]);
    const requestBackend = vi.fn((profile, request) => request.operation === operation
      ? { result: { schemaVersion: 1, agentId, action, state: "waiting" } } : f.requestBackend(profile, request));
    const report = await collectRunsCommand({ ...f, opts, requestBackend });
    expect(report).toMatchObject({ ok: true, action, state: "waiting" });
    expect(formatRunsCommand(report)).toContain("Starts when the agent finishes its current work.");
    expect(requestBackend.mock.calls.map(([,r]) => r).filter(r => r.operation === operation)).toEqual([
      expect.objectContaining({ requiredCapabilities: [operation], body: { schemaVersion: 1, agentId, action } }),
    ]);
    expect(RUNS_HELP).toContain("dure runs " + action);
  }
});

it("does not send context commands to a remote backend", async () => {
  const f = fixture();
  f.backend.profile.transport.kind = "ssh";
  const report = await collectRunsCommand({ ...f, opts: parseRunsOptions(["handover", f.entry.name]) });
  expect(report.error.message).toBe("This command needs a running Claude agent on this computer.");
  expect(operations(f)).not.toContain("agent_runtime.reduce_context.v1");
});

describe("dure runs follow-checks", () => {
  const capability = "agent_runtime.follow_checks.v1";
  const pr = { number: 12, url: "https://github.com/example/app/pull/12", state: "opened" };
  function following(eligibility = {}) {
    const f = fixture();
    f.backend.profile.expected = { capabilities: [capability] };
    f.entry.followChecks = { enabled: false, branch: "agent/fix" };
    let enabled = false;
    const request = f.requestBackend.getMockImplementation();
    f.requestBackend.mockImplementation(async (profile, wire) => {
      if (!wire.operation.startsWith("agent_runtime.follow_checks.")) return request(profile, wire);
      if (wire.body.followChecks && (!f.entry.followChecks.branch || f.entry.followChecks.branch === "(detached)")) {
        throw new BackendTransportError("backend_transport_remote_error", { details: { code: "agent_follow_checks_no_branch" } });
      }
      if (wire.operation.endsWith(".set")) enabled = wire.body.followChecks;
      return { result: { schemaVersion: 1, agentId: f.entry.agentId, followChecks: enabled, ...eligibility } };
    });
    return f;
  }

  it("names the newer claimant when follow-pr on is refused", async () => {
    const f = following({ canFollow: false, claimedBy: "Reviewer" });
    f.entry.followChecks.branch = undefined;
    const report = await collectRunsCommand({ ...f, opts: parseRunsOptions(["follow-pr", f.entry.name, "on"]) });
    expect(report.ok).toBe(false);
    expect(report.error.code).toBe("agent_follow_checks_no_branch");
    expect(formatRunsCommand(report)).toContain("Reviewer now claims the branch");
    expect(formatRunsCommand(report)).not.toContain("no branch of its own");
  });

  it.each([undefined, "Reviewer"])("reports a suspended switch and the newer claimant %s", async (claimedBy) => {
    const status = { canFollow: true };
    const f = following(status);
    const run = (...args) => collectRunsCommand({ ...f, opts: parseRunsOptions(["follow-pr", f.entry.name, ...args]) });
    expect((await run("on")).ok).toBe(true);
    Object.assign(status, { canFollow: false, claimedBy });
    const report = await run();
    expect(formatRunsCommand(report)).toContain("on, but no branch right now");
    if (claimedBy) expect(formatRunsCommand(report)).toContain("Reviewer");
    expect(report.canFollow).toBe(false);
  });

  it.each(["follow-pr", "follow-checks"])("%s reports what each backend follows in words and JSON", async action => {
    for (const reviewsSupported of [true, false]) {
      const f = following();
      if (reviewsSupported) f.backend.profile.expected.capabilities.push("agent_runtime.follow_reviews.v1");
      for (const [args, enabled] of [[[], false], [["on"], true], [[], true], [["off"], false]]) {
        const result = await collectRunsCommand({ ...f, opts: parseRunsOptions([action, f.entry.name, ...args, "--json"]) });
        expect(JSON.parse(JSON.stringify(result))).toMatchObject({ action, ok: true, followChecks: enabled, reviewsSupported });
        expect(formatRunsCommand(result)).toContain(reviewsSupported ? "checks and reviews" : "checks only");
        expect(f.requestBackend.mock.calls.at(-1)[1].requiredCapabilities).toEqual([capability]);
      }
      expect((await collectRunsCommand({ ...f, opts: parseRunsOptions([action, f.entry.name, "sometimes"]) })).ok).toBe(false);
    }
  });

  it("shows outside feedback only for a person and the last review delivery separately", async () => {
    const f = following();
    f.backend.profile.expected.capabilities.push("agent_runtime.follow_reviews.v1");
    const link = pr.url + "#pullrequestreview-123";
    const botLink = pr.url + "#pullrequestreview-124";
    f.entry.followChecks = { enabled: true, outsideReviews: [link], botReviews: [botLink], lastReview: { number: 12, state: "queued" } };
    const shown = await collectRunsCommand({ ...f, opts: parseRunsOptions(["show", f.entry.name, "--json"]) });
    expect(shown.run.followChecks).toEqual(f.entry.followChecks);
    expect(formatRunsCommand(shown)).toContain("Review without confirmed push access, for a person to check: " + link);
    expect(formatRunsCommand(shown)).toContain("Bot review, for a person to check: " + botLink);
    expect(formatRunsCommand(shown)).toContain("Review on #12, waiting for the agent");
    expect(formatRunsCommand(shown)).toContain("Follow checks and reviews on");
  });

  it("shows the branch before a PR, then its link, and confirms both choices", async () => {
    const f = following();
    const { name, agentId } = f.entry;
    const run = (...args) => collectRunsCommand({ ...f, opts: parseRunsOptions(["follow-checks", name, ...args]) });
    expect(formatRunsCommand(await run())).toContain(`${name}: follow checks off, branch agent/fix, no open pull request`);
    expect(f.requestBackend.mock.calls.at(-1)[1].operation).toBe("agent_runtime.follow_checks.get");
    const on = await run("on", "--json");
    expect(on).toMatchObject({ ok: true, followChecks: true, run: { agentId, followChecks: { branch: "agent/fix", enabled: true } } });
    expect(f.requestBackend.mock.calls.at(-1)[1]).toMatchObject({ operation: "agent_runtime.follow_checks.set",
      requiredCapabilities: [capability], body: { schemaVersion: 1, agentId, followChecks: true } });
    f.entry.pullRequests = [pr, { ...pr, number: 13, state: "closed" }];
    expect(formatRunsCommand(await run())).toContain(`follow checks on, branch agent/fix, #12 (${pr.url})`);
    expect((await run("off")).followChecks).toBe(false);
    expect((await run("sometimes")).error.code).toBe("runs_request_invalid");
  });

  it.each([undefined, "(detached)"])("cannot follow a run without its own branch (%s)", async branch => {
    const f = following();
    f.entry.followChecks.branch = branch;
    const status = await collectRunsCommand({ ...f, opts: parseRunsOptions(["follow-checks", f.entry.name]) });
    expect(formatRunsCommand(status)).toContain("no branch of its own");
    const result = await collectRunsCommand({ ...f, opts: parseRunsOptions(["follow-checks", f.entry.name, "on"]) });
    expect(result.ok).toBe(false);
    expect(formatRunsCommand(result)).toContain("This agent has no branch of its own to follow.");
    expect(formatRunsCommand(result)).toContain("dure claim");
    expect(operations(f)).toContain("agent_runtime.follow_checks.set");
  });

  it("refuses an older backend without setting anything or changing show", async () => {
    const f = fixture();
    f.backend.profile.expected = { capabilities: [] };
    const report = await collectRunsCommand({ ...f, opts: parseRunsOptions(["follow-checks", f.entry.name, "on"]) });
    expect(report.error).toMatchObject({ code: "backend_capability_unsupported", details: { capability } });
    expect(operations(f)).not.toContain("agent_runtime.follow_checks.set");
    const show = await collectRunsCommand(f);
    expect(show.run).not.toHaveProperty("followChecks");
    expect(formatRunsCommand(show)).not.toContain("Follow checks");
  });

  it.each([["told", "agent told"], ["waiting", "will tell the agent"], ["unavailable", "agent unavailable, a person is needed"],
    ["queued", "waiting for the agent"], ["withdrawn", "not sent, the commit or its checks changed"],
    ["unknown", "waiting for GitHub's answer"], ["cancelled", "cancelled by a person"],
    ["uncertain", "delivery uncertain, a person is needed"], ["retry", "will try again"]])
  ("shows %s in words and JSON only when negotiated", async (state, words) => {
    const f = following();
    f.entry.followChecks = { enabled: true, branch: "agent/fix", lastFailure: { number: 12, headCommit: "a".repeat(40), state } };
    const shown = await collectRunsCommand({ ...f, opts: parseRunsOptions(["show", f.entry.name, "--json"]) });
    expect(f.requestBackend.mock.calls[0][1].requiredCapabilities).toContain(capability);
    expect(JSON.parse(JSON.stringify(shown)).run.followChecks).toEqual(f.entry.followChecks);
    expect(formatRunsCommand(shown)).toContain(`Follow checks on, #12 on aaaaaaa, ${words}`);
    if (state === "queued") expect(formatRunsCommand(shown).split("\n")).toContain("Follow checks on, #12 on aaaaaaa, waiting for the agent");
  });
});

it.each([
  ["uncertain", "The new conversation started, but its handover may not have arrived. Open the agent in Dure to send it again or to dismiss it."],
  ["starting", "The new conversation is starting. If it asks a question in its terminal, answer it there."],
])("reports a handover that is %s without requesting another restart", async (state, words) => {
  const f = fixture();
  const operation = "agent_runtime.reduce_context.v1";
  f.backend.profile.expected = { capabilities: [operation] };
  const result = { schemaVersion: 1, agentId: f.entry.agentId, action: "handover", state };
  const requestBackend = (profile, request) => request.operation === operation
    ? { result } : f.requestBackend(profile, request);
  const opts = parseRunsOptions(["handover", f.entry.name, "--backend", "local", "--json"]);
  const report = await collectRunsCommand({ ...f, opts, requestBackend });
  expect(report).toMatchObject({ ok: true, action: "handover", state });
  expect(formatRunsCommand(report)).toBe(words);
  for (const action of ["handover", "compact"])
    expect(RUNS_HELP).toContain(`dure runs ${action} <agent> [--backend ID] [--json]`);
});

describe("one reader for an observed pull request", () => {
  const capability = "agent_runtime.pr_review.v1";
  const head = "7ac412e" + "1".repeat(33);
  const run = async (args, review, capabilities = [capability], transport = "local") => {
    const rejected = review instanceof Error;
    const f = fixture();
    f.backend.profile.expected = { capabilities };
    f.backend.profile.transport.kind = transport;
    if (args.includes("--backend")) f.backend.profile.id = args[args.indexOf("--backend") + 1];
    f.entry.name = "Orbit";
    f.page.runs.push({ ...f.entry, agentId: "agent-finch", operationId: "run-finch", name: "Finch" });
    const requests = [];
    const requestBackend = async (profile, request) => {
      if (request.operation.startsWith("agent_runtime.pr_review.")) {
        requests.push(request);
        if (rejected) throw review;
        if (review === null) return null;
        return { result: { schemaVersion: 1, number: 42, reader: "Finch", id: "17", head, ...review } };
      }
      if (request.operation === "agent_spawn.list") {
        return { result: { ...f.page, runs: f.page.runs.filter(entry => entry.name === request.body.selector) } };
      }
      return f.requestBackend(profile, request);
    };
    const report = await collectRunsCommand({ ...f, requestBackend, opts: parseRunsOptions(args.includes("--") ? args : [...args, "--json"]) });
    return { report, text: formatRunsCommand(report), code: runsCommandExitCode(report), requests, author: f.entry.agentId };
  };
  const review = ["review", "Orbit", "42", "--reader", "Finch"];
  it.each([
    [{ state: "waiting" }, "PR #42 waits for Finch's yes on 7ac412e. Don't merge yet."],
    [{ state: "waiting", previous: "6ae32d9" + "b".repeat(33) }, "Finch's yes was for 6ae32d9. PR #42 now waits for its yes on 7ac412e."],
    [{ state: "waiting", previous: "6ae32d9" + "b".repeat(33), previousAnsweredBy: "person" }, "The person's yes was for 6ae32d9. PR #42 now waits for Finch's yes on 7ac412e."],
    [{ state: "not-yet", reason: '이전 "결제"\n기록' }, 'Not yet from Finch: 이전 "결제"\n기록'],
    [{ state: "not-yet", reason: "Keep it.", answeredBy: "person" }, "Not yet from the person: Keep it."],
    [{ state: "yes" }, head],
  ])("shows %j and only lets an approved head through", async (reply, expected) => {
    const { report, text, code, requests, author } = await run(review, reply);
    expect(text).toBe(expected);
    expect(code === 0).toBe(reply.state === "yes");
    expect(requests).toMatchObject([{ requiredCapabilities: [capability], body: {
      agentId: author, readerId: "agent-finch", number: 42,
    } }]);
    expect(JSON.parse(JSON.stringify(report)).review).toMatchObject({ head, ...reply });
  });
  it("refuses a partial approval", async () => {
    expect((await run(review, { state: "yes", head: "7ac412e" })).code).not.toBe(0);
  });
  it.each([["yes"], ["not-yet", "결제 내역"], ["not-yet", '  "first"\nsecond  ']])("answers %s without naming a caller", async (...answer) => {
    const { requests, code, report } = await run(["answer", "17", ...answer], { state: answer[0], reason: answer[1] });
    expect(requests[0].body).toEqual({ schemaVersion: 1, id: "17", answer: answer[0], ...(answer[1] && { reason: answer[1] }) });
    expect(report.review.state).toBe(answer[0]);
    expect(code).toBe(0);
  });
  it("gives the update step without asking an old backend", async () => {
    for (const args of [review, ["answer", "17", "yes"]]) {
      const { requests, code, text } = await run(args, {}, []);
      expect(requests).toEqual([]);
      expect(code).not.toBe(0);
      expect(text).toBe("This Dure backend can't ask another agent yet. Update it.");
    }
  });
  it("keeps the update advice if a profile overstates the backend", async () => {
    const old = Object.assign(new Error("missing"), { code: "backend_transport_capability_missing" });
    expect((await run(review, old)).text).toBe("This Dure backend can't ask another agent yet. Update it.");
  });
  it("does not send a remote answer from a gateway process", async () => {
    const result = await run(["answer", "17", "yes"], { state: "yes" }, [capability], "ssh");
    expect(result.requests).toEqual([]);
    expect(result.code).not.toBe(0);
    expect(result.text).toBe("Answer from the reader's own Chat or terminal on this computer.");
  });
  it.each([
    { state: "yes", head: "7ac412e" }, { state: "yes", reader: 1 }, { state: "yes", id: "x" },
    { state: "refused" }, { state: "not-yet" },
    { state: "yes", schemaVersion: 2 }, null,
  ])("reports a malformed reply as runs_response_invalid %j", async reply => {
    const result = await run(review, reply);
    expect(result.report.error?.code).toBe("runs_response_invalid");
    expect(result.code).not.toBe(0);
  });
  it.each([
    [{ state: "waiting", previous: "abcdef" }, "Finch's yes was for abcdef. PR #42 now waits for its yes on 7ac412e.", 2],
    [{ state: "yes", proof: {} }, head, 0],
  ])("leaves previous and proof to the backend for %j", async (reply, expected, exit) => {
    const { text, code, report } = await run(review, reply);
    expect(text).toBe(expected);
    expect(code).toBe(exit);
    expect(report.review).toMatchObject(reply);
  });
  it("names a non-default backend in a question and accepts a leading dash after --", async () => {
    const result = await run([...review, "--backend", "work"], { state: "waiting" });
    expect(result.requests[0].body.backend).toBe("work");
    expect(RUNS_HELP).toContain("answer ID yes [--backend ID]");
    expect(RUNS_HELP.replace(/\s+/g, " ")).toContain('not-yet -- "-');
    const reply = await run(["answer", "17", "not-yet", "--json", "--", "-missing"], { state: "not-yet", reason: "-missing" });
    expect(reply.requests[0].body.reason).toBe("-missing");
  });
  it("explains the explicit retry after uncertain typing", async () => {
    const retry = await run(review, { state: "waiting", retried: true });
    expect(retry.text).toContain("another reader");
    expect(retry.text).toContain("again");
  });
});

describe("the project reader", () => {
  async function command(reader, reply, capabilities = ["projects.reader"]) {
    const { collectProjectCommand, formatProjectCommand, projectCommandExitCode } = await import("../cli/lib/project-client.mjs");
    const f = fixture();
    f.entry.name = "Finch";
    f.backend.profile.default = true;
    f.backend.profile.expected = { capabilities };
    const sent = [];
    const requestBackend = async (profile, request) => {
      if (request.operation !== "projects.reader") return f.requestBackend(profile, request);
      sent.push(request);
      if (reply instanceof Error) throw reply;
      return { backend: { id: "local", generation: "one", protocol: { major: 1, minor: 0 }, capabilities },
        result: { schemaVersion: 1, projectId: "app", readerId: f.entry.agentId, reader: "Finch", ended: false,
          paths: ["/db/", "*.rs", "/docs/", "/ci/", "*.sql", "payments/"], ...reply } };
    };
    const report = await collectProjectCommand({ ...f, action: "reader", projectId: "app", reader, requestBackend });
    return { text: formatProjectCommand(report), code: projectCommandExitCode(report), sent, id: f.entry.agentId, report };
  }
  it("resolves the whole agent ID, shows every path and distinguishes off from show", async () => {
    const set = await command("Finch");
    expect(set.sent).toEqual([{ operation: "projects.reader", requiredCapabilities: ["projects.reader"],
      body: { schemaVersion: 1, projectId: "app", readerId: set.id } }]);
    expect(set.code).toBe(0);
    expect(set.text.split("\n")).toEqual(["Finch", "/db/", "*.rs", "/docs/", "/ci/", "*.sql", "payments/"]);
    const show = await command(undefined, { ended: true });
    expect(show.sent[0].body).toEqual({ schemaVersion: 1, projectId: "app" });
    expect(show.text).toContain("Finch has ended. Choose another reader.");
    const off = await command("--off", { readerId: null, reader: null, paths: ["all files (no CODEOWNERS)"] });
    expect(off.sent[0].body).toEqual({ schemaVersion: 1, projectId: "app", off: true });
    expect(off.text).toBe("Off\nall files (no CODEOWNERS)");
  });
  it("explains a missing capability before selecting an agent or after a stale profile", async () => {
    const old = await command("Finch", {}, ["agent_runtime.pr_review.v1"]);
    expect(old.sent).toEqual([]);
    expect(old.code).toBe(2);
    expect(old.text).toBe("This Dure backend can't set a project reader yet. Update it.");
    const missing = Object.assign(new Error("missing"), { code: "backend_transport_capability_missing" });
    expect((await command(undefined, missing)).text).toBe(old.text);
  });
  it("shows the reader's current question in local time and exposes the numbers in JSON", async () => {
    const question = { number: 42, sinceMs: new Date(2026, 11, 28, 14, 5).getTime(), waiting: 12 };
    const busy = await command(undefined, { question });
    expect(busy.text.split("\n")[0]).toBe("Finch has PR #42 since 14:05. 12 more wait.");
    expect(busy.report.question).toEqual(question);
    expect((await command(undefined, { question: { ...question, waiting: 1 } })).text).toContain("1 more waits.");
    expect((await command(undefined, { question: { ...question, waiting: 0 } })).text.split("\n")[0])
      .toBe("Finch has PR #42 since 14:05.");
    expect((await command(undefined, { question: { ...question, waiting: -1 } })).code).toBe(2);
  });
  it("shows why a selected reader cannot answer now without dropping the paths", async () => {
    const unavailable = "Finch can't be woken by a message. Start it or choose another reader.";
    const result = await command(undefined, { unavailable });
    expect(result.text.split("\n")).toEqual([unavailable, "/db/", "*.rs", "/docs/", "/ci/", "*.sql", "payments/"]);
    expect(result.report.unavailable).toBe(unavailable);
  });
  it("prints the refusal and rejects partial settings", async () => {
    const message = "Finch has ended. Choose another reader.";
    const refused = await command("Finch", { state: "refused", message });
    expect(refused.text).toBe(message);
    expect(refused.code).toBe(2);
    expect((await command(undefined, { paths: null })).code).toBe(2);
  });
});

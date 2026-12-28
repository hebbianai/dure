import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, expect, test, vi } from "vitest";
import { collectWait, parseWaitArguments, runWaitCommand } from "../cli/lib/wait-command.mjs";
import { projectSession } from "../cli/lib/session-runtime-projection.mjs";
import { collectSessionQuery } from "../cli/lib/session-query.mjs";
import { AGENT_SPAWN_CONVERSATION_OBSERVATION_CAPABILITY, collectAgentSpawnQuery } from "../cli/lib/agent-spawn-query.mjs";
import { readDelegatedWorkflow } from "../cli/lib/workflow-completion.mjs";
import { receipt, succeededNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";
import { runOf, runtimeOf, sendBackend } from "./fixtures/send-backend.mjs";
import { listen, localBackendServer, managedLocalCatalog } from "./fixtures/local-backend.mjs";
import { hmuxSession, hostGeneration, installHmuxStub, installRemoteBackendFixture, runSessionCliAsync, writeRegistry } from "./lib/dure-session-test-fixture.mjs";

const roots = [];
const cli = path.resolve(import.meta.dirname, "../cli/dure.mjs");
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

function fixture({ count = "1", status = 0 } = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-wait-"));
  roots.push(root);
  const session = hmuxSession(1, {
    agentRuntimeState: {
      terminal_epoch: "terminal-1", revision: "2", observed_through_output_seq: "12",
      lifecycle: "running", activity: "waiting", attention: "none", attention_id: null,
      source: "provider_event", turn_completed_count: count,
    },
  });
  const hmux = installHmuxStub(root, session, { status });
  writeRegistry(root, [{
    id: "agent-1", name: "worker", sessionId: "session-1", provider: "codex", kind: "pty",
    runtimeBinding: { runtime: "hmux_managed_v1", source: "local", hostId: "local", ...hostGeneration() },
  }]);
  return {
    root, session,
    run: (...args) => spawnSync(process.execPath, [cli, "wait", ...args], {
      encoding: "utf8", timeout: 10000,
      env: { PATH: process.env.PATH, HOME: root, DURE_HOME: root, DURE_APP_CHANNEL: "stable", DURE_HMUX_BIN: hmux, HMUX_DISCOVERY_ROOT: path.join(root, "discovery") },
    }),
  };
}

test("a failed runtime observation is unknown, never successful session completion", () => {
  const { run } = fixture({ status: 2 });
  const result = run("worker", "--timeout", "1", "--json");
  expect(result.status, result.stdout + result.stderr).toBe(2);
  expect(JSON.parse(result.stdout)).toMatchObject({ apiVersion: "dure.wait/v1", state: "unknown" });
});

// project/name is the same for both, so it cannot select either (#2454).
test("refuses a name two Agents of one project share, and names each by Agent ID with the backend it runs on", () => {
  const { root } = fixture();
  const remote = installRemoteBackendFixture(root, []);
  const agent = (id, placement) => ({ id, name: "worker", project: "fixture", sessionId: `session-${id}`, provider: "codex",
    kind: "pty", runtimeBinding: { runtime: "hmux_managed_v1", source: "local", hostId: "local", ...hostGeneration(), ...placement } });
  writeRegistry(root, [agent("agent-1"), agent("agent-twin", { source: "ssh", hostId: "host-1", backendProfileId: "remote-build" })]);
  const refusal = (...args) => {
    const result = spawnSync(process.execPath, [cli, "wait", "fixture/worker", "--timeout", "0", "--json", ...args], {
      encoding: "utf8", timeout: 10000,
      env: { PATH: `${remote.bin}${path.delimiter}${process.env.PATH}`, HOME: root, DURE_HOME: root,
        DURE_APP_CHANNEL: "stable", HMUX_DISCOVERY_ROOT: path.join(root, "discovery"),
        DURE_BACKEND_KNOWN_HOSTS_FILE: remote.knownHostsFile, DURE_BACKEND_SSH_REFERENCE_PROFILE: "remote-build",
        DURE_SESSION_REQUEST_LOG: remote.requestLog },
    });
    expect(result.status, result.stdout + result.stderr).toBe(2);
    const report = JSON.parse(result.stdout);
    expect(report).toMatchObject({ state: "unknown", error: { code: "wait_arguments_invalid" } });
    return report.error.message.split("\n");
  };
  // The binding check refuses a wait on any other backend than the one the
  // list places its Agent on, so each suggestion names that one.
  expect(refusal().filter((line) => line.startsWith("    "))).toEqual([
    "    dure wait agent-1", "    dure wait agent-twin --backend remote-build"]);
  expect(refusal("--backend", "remote-build").filter((line) => line.startsWith("    "))).toEqual([
    "    dure wait agent-1 --backend local", "    dure wait agent-twin --backend remote-build"]);
});

function snapshot({ count = "0", revision = "1", runtime = {}, session = {} } = {}) {
  return { session: projectSession(hmuxSession(1, {
    agentRuntimeState: {
      terminal_epoch: "terminal-1", revision, observed_through_output_seq: "12",
      lifecycle: "running", activity: "working", attention: "none", attention_id: null,
      source: "provider_event", turn_completed_count: count, ...runtime,
    }, ...session,
  }), 1000) };
}

function sequence(reports) {
  let index = 0;
  return vi.fn(async () => reports[Math.min(index++, reports.length - 1)]);
}

function observe(reports, { args = ["session-1", "--workspace", "workspace-1"], ...adapters } = {}) {
  let elapsed = 0;
  const querySession = sequence(reports);
  const options = parseWaitArguments([...args, "--timeout", "2"]);
  return {
    querySession,
    result: collectWait(options, { querySession, now: () => elapsed,
      pause: async (ms) => { elapsed += ms; }, ...adapters }),
  };
}

test("a manual compaction between turns cannot satisfy dure wait", async () => {
  const { result } = observe([
    snapshot({ runtime: { activity: "waiting", compacting_since_unix_ms: 900 } }),
    snapshot({ revision: "2", runtime: { activity: "waiting" } }),
  ]);
  expect(await result).toMatchObject({ state: "unknown", exitCode: 124, error: { code: "wait_timeout" } });
});

test("unchanged output and waiting activity cannot replace a completion event", async () => {
  const { result, querySession } = observe([snapshot({ runtime: { activity: "waiting" } })]);
  expect(await result).toMatchObject({ state: "unknown", exitCode: 124, error: { code: "wait_timeout" } });
  expect(querySession).toHaveBeenCalledTimes(4);
});

test("ignores an older revision and completes only the pinned next counter", async () => {
  const { result, querySession } = observe([
    snapshot({ revision: "10", count: "4" }),
    snapshot({ revision: "9", count: "99" }),
    snapshot({ revision: "10", count: "4" }),
    snapshot({ revision: "11", count: "5" }),
  ]);
  expect(await result).toMatchObject({ state: "completed", target: { afterTurn: "4" }, observation: { revision: "11", turnCompletedCount: "5" } });
  expect(querySession).toHaveBeenCalledTimes(4);
});

test("duplicate completion snapshots do not count as a new response", async () => {
  const { result } = observe([snapshot({ count: "1" })]);
  expect(await result).toMatchObject({ state: "unknown", target: { afterTurn: "1" }, exitCode: 124 });
});

test("a replacement generation cannot complete the original response", async () => {
  const { result } = observe([snapshot(), snapshot({ count: "1", session: { host_instance_id: "host-2" } })]);
  expect(await result).toMatchObject({ state: "unknown", exitCode: 2, error: { code: "wait_generation_changed" }, target: { generation: { hostInstanceId: "host-1" } } });
});

test("counter comparisons preserve values above JavaScript's safe integer range", async () => {
  const { result } = observe([snapshot({ count: "9007199254740993" }), snapshot({ count: "9007199254740994", revision: "2" })]);
  expect(await result).toMatchObject({ state: "completed", target: { afterTurn: "9007199254740993" } });
});

test("lost observation preserves the response cursor so a later invocation can resume", async () => {
  const first = await observe([snapshot({ count: "4" }), { error: { code: "hmux_session_query_unavailable" } }]).result;
  expect(first).toMatchObject({ state: "unknown", exitCode: 2, target: { afterTurn: "4", terminalEpoch: "terminal-1" } });
  const second = await observe([snapshot({ count: "5" })], {
    args: [first.target.sessionId, "--workspace", first.target.workspaceId, "--after-turn", first.target.afterTurn, "--terminal-epoch", first.target.terminalEpoch],
  }).result;
  expect(second).toMatchObject({ state: "completed", exitCode: 0 });
});

test.each([
  [snapshot({ runtime: { lifecycle: "exited" }, session: { health: "exited" } }), "unknown", "wait_response_exited"],
  [snapshot({ runtime: { attention: "approval_required" } }), "unknown", "wait_response_attention_required"],
  [snapshot({ session: { health: "unprobed" } }), "unknown", "wait_response_unavailable"],
])("does not turn exit, attention or missing observation into success", async (report, state, code) => {
  expect(await observe([report]).result).toMatchObject({ state, error: { code } });
});

test("interrupting the observer does not submit control operations", async () => {
  const abort = new AbortController();
  const { result, querySession } = observe([snapshot()], { signal: abort.signal, pause: async () => abort.abort() });
  expect(await result).toMatchObject({ state: "unknown", exitCode: 130 });
  expect(querySession).toHaveBeenCalledTimes(1);
  expect(querySession.mock.calls[0][0]).toMatchObject({ action: "show", sessionId: "session-1", workspaceId: "workspace-1" });
});

test("resolves a name once even if the registry changes during observation", async () => {
  const registry = { state: "available", agents: [{ name: "worker", runtimeBinding: { runtime: "hmux_managed_v1", source: "local", hostId: "local", ...hostGeneration() } }] };
  const querySession = sequence([snapshot(), snapshot({ count: "1", revision: "2" })]);
  const { result } = observe([], {
    args: ["worker"], registry, querySession,
    pause: async () => { registry.agents[0].runtimeBinding.sessionId = "replacement-session"; },
  });
  expect(await result).toMatchObject({ state: "completed", target: { sessionId: "session-1" } });
  expect(querySession.mock.calls.map(([request]) => request.sessionId)).toEqual(["session-1", "session-1"]);
});

test("waits for a listed Agent on a server through the backend that runs it, and no other", async () => {
  const registry = { state: "available", agents: [{ id: "agent-1", name: "worker", runtimeBinding: { runtime: "hmux_managed_v1",
    source: "ssh", hostId: "host-Ab3xYz_1", backendProfileId: "devbox", ...hostGeneration() } }] };
  const wait = (id) => observe([], {
    args: ["worker"], registry, querySession: sequence([snapshot(), snapshot({ count: "1", revision: "2" })]),
    backend: { profile: { id, transport: { kind: id === "local" ? "local" : "ssh" } } },
  }).result;
  expect(await wait("devbox")).toMatchObject({ state: "completed", target: { sessionId: "session-1" } });
  await expect(Promise.resolve().then(() => wait("vm-2")).then((report) => report.error?.message ?? ""))
    .resolves.toContain("exact backend with --backend");
});

test("run waiting reuses status only and does not imply response or task completion", async () => {
  const completed = succeededNativeReceipt();
  const requestBackend = sequence([
    { result: { schemaVersion: 1, receipt: receipt() } },
    { result: { schemaVersion: 1, receipt: completed } },
  ]);
  const { result } = observe([], {
    args: ["--operation-id", completed.operationId],
    backend: { profile: { id: "fixture", transport: { kind: "local" } } },
    queryRun: (options) => collectAgentSpawnQuery({ ...options, requestBackend }),
  });
  expect(await result).toMatchObject({ state: "completed", subject: "run", observation: { state: "succeeded" } });
  expect(requestBackend.mock.calls.map(([, request]) => request.operation)).toEqual(["agent_spawn.status", "agent_spawn.status"]);
});

test.each([
  ["failed", "failed", 1], ["manual_intervention_required", "failed", 1],
  ["prompt_delivery_uncertain", "unknown", 2], ["retry_required", "unknown", 2],
])("run %s never becomes a successful wait or a new execution", async (state, outcome, exitCode) => {
  const queryRun = sequence([{ receipt: { operationId: "op-1", state, lastSequence: 1, terminalCode: "fixture_failure" } }]);
  expect(await observe([], { args: ["--operation-id", "op-1"], queryRun }).result)
    .toMatchObject({ state: outcome, exitCode });
  expect(queryRun).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ action: "status", operationId: "op-1" }));
});

test("task waiting keeps the exact dispatch generation separate from runtime idleness", async () => {
  const queryTask = sequence([{ receipt: { status: "active" } }, { receipt: { status: "completed", result: "verified" } }]);
  const { result } = observe([], { args: ["--task", "task.a", "--dispatch", "dispatch.a", "--generation", "7"], queryTask });
  expect(await result).toMatchObject({ state: "completed", subject: "task", target: { taskId: "task.a", dispatchId: "dispatch.a", generation: 7 } });
  for (const [request] of queryTask.mock.calls) expect(request).toMatchObject({ taskId: "task.a", dispatchId: "dispatch.a", generation: 7 });
});

test.each([
  [[], "Say what to wait for: an agent's name or ID, or --message, --children, --operation-id or --task. See dure wait --help."],
  [["worker", "other"], "dure wait takes one agent or session, not 2."],
  [["worker", "--until", "acknowledged"], "--until goes with dure wait --message RECEIPT_PATH, not with dure wait AGENT."],
  [["worker", "--after", "cursor"], "--after goes with dure wait --children next|any|all, not with dure wait AGENT."],
  [["--message", "receipt.json", "--after-turn", "3"], "--after-turn goes with dure wait AGENT, not with dure wait --message RECEIPT_PATH."],
  [["worker", "--message", "receipt.json"], 'dure wait --message RECEIPT_PATH takes no agent: the tracking file names it. Leave out "worker".'],
  [["--operation-id", "op-1", "worker"], 'dure wait --operation-id ID takes no agent. Leave out "worker".'],
  [["--operation-id", "op-1", "--task", "task.a"], "A wait has one target: give one of --operation-id, --task."],
  [["--message", "receipt.json", "--children", "next"], "A wait has one target: give one of --children, --message."],
  [["--children", "next", "parent", "other"], "dure wait --children takes one parent at most."],
  [["--first-prompt", "epoch-1", "--workspace", "workspace-1"],
    "--first-prompt needs one Session ID: dure wait SESSION --workspace ID --first-prompt EPOCH."],
])("names what is wrong with the choice of a wait's target: %j", (args, message) => {
  let refusal;
  try { parseWaitArguments(args); } catch (error) { refusal = error; }
  expect(refusal).toMatchObject({ code: "wait_arguments_invalid", message });
});

// One that isn't there, and one "inside" a file, which the system reports another way.
test.each([path.join(os.tmpdir(), "dure-wait-test-no-such-receipt.json"), path.join(cli, "receipt.json")])(
  "says that a tracking file isn't there, and where its path comes from: %s", async (missing) => {
  const resolveContext = vi.fn();
  const output = vi.fn();
  expect(await runWaitCommand(["--message", missing, "--json"], { resolveContext, output })).toBe(2);
  expect(resolveContext).not.toHaveBeenCalled();
  expect(JSON.parse(output.mock.calls[0][0]).error).toEqual({ code: "wait_arguments_invalid",
    message: `No tracking file at ${missing}: --message takes the receiptPath that dure send --track printed.` });
});

test.each([
  ["worker", "--after-turn", "0"], ["worker", "--timeout", "nope"],
  ["--operation-id", "op-1", "--task", "task.a"], ["--task", "task.a"],
])("invalid targets fail before backend or runtime selection: %j", async (...args) => {
  const resolveContext = vi.fn();
  const output = vi.fn();
  expect(await runWaitCommand([...args, "--json"], { resolveContext, output })).toBe(2);
  expect(resolveContext).not.toHaveBeenCalled();
  expect(JSON.parse(output.mock.calls[0][0])).toMatchObject({ state: "unknown", error: { code: "wait_arguments_invalid" } });
});

test("exact-session response waiting needs no registry or app server", () => {
  const { run, root } = fixture();
  fs.unlinkSync(path.join(root, "agents.json"));
  const result = run("session-1", "--workspace", "workspace-1", "--after-turn", "0", "--terminal-epoch", "terminal-1", "--json");
  expect(result.status, result.stdout + result.stderr).toBe(0);
  expect(JSON.parse(result.stdout)).toMatchObject({ state: "completed", subject: "response" });
});

test("the real SSH adapter inspects the pinned remote session without a local fallback", () => {
  const { root, session } = fixture();
  const remote = installRemoteBackendFixture(root, [session]);
  const result = spawnSync(process.execPath, [cli, "wait", "session-1", "--workspace", "workspace-1", "--backend", "remote-build", "--after-turn", "0", "--terminal-epoch", "terminal-1", "--json"], {
    encoding: "utf8", timeout: 10000,
    env: {
      PATH: `${remote.bin}${path.delimiter}${process.env.PATH}`, HOME: root,
      DURE_HOME: root, DURE_APP_CHANNEL: "stable", HMUX_DISCOVERY_ROOT: path.join(root, "discovery"),
      DURE_BACKEND_KNOWN_HOSTS_FILE: remote.knownHostsFile,
      DURE_BACKEND_SSH_REFERENCE_PROFILE: "remote-build",
      DURE_SESSION_REQUEST_LOG: remote.requestLog,
    },
  });
  expect(result.status, result.stdout + result.stderr).toBe(0);
  expect(JSON.parse(result.stdout)).toMatchObject({ state: "completed", backendId: "remote-build" });
  const requests = fs.readFileSync(remote.requestLog, "utf8").trim().split("\n").map(JSON.parse);
  expect(requests).toEqual([expect.objectContaining({ operation: "sessions.show", body: { schemaVersion: 1, sessionId: "session-1", workspaceId: "workspace-1" } })]);
});

test("a transient observation timeout re-queries the same response without changing its cursor", async () => {
  const { result, querySession } = observe([snapshot(), { error: { code: "hmux_session_query_timeout" } }, snapshot({ count: "1", revision: "2" })]);
  expect(await result).toMatchObject({ state: "completed", target: { afterTurn: "0" } });
  expect(querySession).toHaveBeenCalledTimes(3);
});

test("a transient failed Host probe preserves the exact cursor until completion", async () => {
  const { result, querySession } = observe([
    snapshot({ count: "37" }),
    snapshot({ session: { health: "unprobed" } }),
    snapshot({ count: "38", revision: "2" }),
  ]);
  expect(await result).toMatchObject({ state: "completed", target: { afterTurn: "37", terminalEpoch: "terminal-1" } });
  expect(querySession).toHaveBeenCalledTimes(3);
});

test("persistent failed probes reach the requested deadline with actionable diagnostics", async () => {
  const result = await observe([snapshot({ count: "37" }), snapshot({ session: { health: "unprobed" } })]).result;
  expect(result).toMatchObject({ state: "unknown", exitCode: 124, durationMs: 2000,
    diagnostic: { reason: "host_generation_unobserved", exactGeneration: false },
    observation: { turnCompletedCount: "37" },
    nextAction: { kind: "inspect_then_resume", resume: ["dure", "wait", "session-1", "--workspace", "workspace-1", "--after-turn", "37", "--terminal-epoch", "terminal-1", "--json"] },
  });
});

test("an exact Host with no response observer reports a distinct reason and preserves recovery", async () => {
  const report = snapshot();
  report.session.runtime.agentRuntimeState = null;
  const result = await observe([snapshot({ count: "37" }), report]).result;
  expect(result).toMatchObject({ exitCode: 2, durationMs: 500,
    diagnostic: { reason: "response_observation_missing", exactGeneration: true },
    nextAction: { kind: "inspect_then_resume" },
    target: { afterTurn: "37", terminalEpoch: "terminal-1" },
  });
});

test("the existing session boundary refuses a different session's completion", async () => {
  const wrong = hmuxSession(2);
  const { result } = observe([], {
    querySession: (options) => collectSessionQuery({ ...options,
      execute: async () => ({ kind: "success", stdout: JSON.stringify(wrong), stderr: "" }),
    }),
  });
  expect(await result).toMatchObject({ state: "unknown", exitCode: 2, error: { code: "dure_session_query_identity_mismatch" } });
});

test("the existing task boundary refuses an earlier dispatch generation's completion", async () => {
  const { result } = observe([], {
    args: ["--task", "task.a", "--dispatch", "dispatch.a", "--generation", "7"],
    backend: { profile: { id: "fixture", transport: { kind: "local" } } },
    queryTask: (options) => readDelegatedWorkflow({ ...options,
      requestBackend: async () => ({ result: { schemaVersion: 1, receipt: {
        schemaVersion: 1, taskId: "task.a", dispatchId: "dispatch.a", generation: 6, status: "completed",
      } } }),
    }),
  });
  expect(await result).toMatchObject({ state: "unknown", exitCode: 2, error: { code: "workflow_show_receipt_invalid" } });
});

test.each([
  ["run", ["--operation-id", succeededNativeReceipt().operationId], "agent_spawn.status", { schemaVersion: 1, receipt: succeededNativeReceipt() }],
  ["task", ["--task", "task.a", "--dispatch", "dispatch.a", "--generation", "7"], "workflow.delegate_once.show", { schemaVersion: 1, receipt: { schemaVersion: 1, taskId: "task.a", dispatchId: "dispatch.a", generation: 7, status: "completed" } }],
])("the real CLI %s wait reads the backend contract without submitting work", (subject, args, operation, payload) => {
  const { root } = fixture();
  fs.unlinkSync(path.join(root, "agents.json"));
  const remote = installRemoteBackendFixture(root, [], { capabilities: [operation], results: { [operation]: payload } });
  const result = spawnSync(process.execPath, [cli, "wait", ...args, "--backend", "remote-build", "--json"], {
    encoding: "utf8", timeout: 10000,
    env: {
      PATH: `${remote.bin}${path.delimiter}${process.env.PATH}`, HOME: root, DURE_HOME: root,
      DURE_APP_CHANNEL: "stable", HMUX_DISCOVERY_ROOT: path.join(root, "discovery"),
      DURE_BACKEND_KNOWN_HOSTS_FILE: remote.knownHostsFile,
      DURE_BACKEND_SSH_REFERENCE_PROFILE: "remote-build", DURE_SESSION_REQUEST_LOG: remote.requestLog,
    },
  });
  expect(result.status, result.stdout + result.stderr).toBe(0);
  expect(JSON.parse(result.stdout)).toMatchObject({ subject, state: "completed" });
  const requests = fs.readFileSync(remote.requestLog, "utf8").trim().split("\n").map(JSON.parse);
  expect(requests.map(request => request.operation)).toEqual([operation]);
});

test("a partial name projection cannot certify an unambiguous target", async () => {
  const { result, querySession } = observe([], { args: ["worker"], registry: { state: "partial", agents: [{ name: "worker", runtimeBinding: hostGeneration() }] } });
  expect(await result).toMatchObject({ state: "unknown", exitCode: 2 });
  expect(querySession).not.toHaveBeenCalled();
});

test("a prior Host completion cursor observes a fast response without reading terminal text", () => {
  const { run } = fixture();
  const result = run("worker", "--after-turn", "0", "--terminal-epoch", "terminal-1", "--timeout", "1", "--json");
  expect(result.status, result.stdout + result.stderr).toBe(0);
  expect(JSON.parse(result.stdout)).toMatchObject({
    apiVersion: "dure.wait/v1", state: "completed", subject: "response",
    target: { sessionId: "session-1", workspaceId: "workspace-1", afterTurn: "0" },
    observation: { turnCompletedCount: "1", source: "provider_event" },
  });
});

// A Chat runtime's provider runs in a Session whose Host is never told when a
// turn starts or ends, so that Session's own row can never complete a wait.
const chatRun = {
  agentId: "agent-a", operationId: "spawn-a", name: "a", providerId: "claude", workspaceId: "workspace-a",
  projectId: "dure", launchState: "succeeded", createdAtMs: 1, updatedAtMs: 1,
};
const chatConversation = (turnCompletedSequence) => ({
  state: "observed", interactionSessionId: "chat-a", timelineEpoch: "timeline-a",
  activity: "working", attention: "none", quiescent: false, turnCompletedSequence,
});
const chatRow = hmuxSession(1, { agentRuntimeState: null, chatRuntime: { ...chatConversation("3"), agentId: "agent-a",
  name: "a", lifecycle: "running", executionProfile: { kind: "provider_default" } } });
const chatResults = {
  "agent_spawn.list": { schemaVersion: 1, runs: [chatRun], nextCursor: null },
  "agent_spawn.status": { schemaVersion: 1, receipt: { operationId: "spawn-a" }, conversation: chatConversation("3") },
};
const chatCapabilities = ["sessions.show", "agent_spawn.list", "agent_spawn.status", AGENT_SPAWN_CONVERSATION_OBSERVATION_CAPABILITY];
const chatBackend = { profile: { id: "local", transport: { kind: "local" },
  expected: { capabilities: [AGENT_SPAWN_CONVERSATION_OBSERVATION_CAPABILITY] } } };

test("wait completes only the replacement's turn when a removed Agent used its name", async () => {
  const old = runOf({ agentId: "agent-old", name: "worker", workspaceId: "workspace-old", updatedAtMs: 3 });
  const current = runOf({ agentId: "agent-chat", name: "worker", createdAtMs: 2, updatedAtMs: 2 });
  const f = sendBackend({ runs: [old, current], answers: {
    "agent_runtime.projection.inspect": ({ body: { agentId } }) => agentId === old.agentId
      ? { ...runtimeOf(agentId, { state: "closed" }), closedBy: "agent_removal" }
      : runtimeOf(agentId, { interactionProfile: "structured_protocol" }),
  } });
  const observeRun = sequence(["3", "3", "4"].map(chatConversation));
  const output = vi.fn();
  const exit = await runWaitCommand(["worker", "--json"], { output, resolveContext: async () => ({
    backend: chatBackend, requestBackend: f.requestBackend, observeRun, pause: async () => {},
    listRuns: async ({ selector }) => ({ page: (await f.requestBackend(null, { operation: "agent_spawn.list", body: { selector } })).result }),
  }) });
  expect(exit).toBe(0);
  expect(JSON.parse(output.mock.calls[0][0])).toEqual({ apiVersion: "dure.wait/v1", subject: "response", state: "completed",
    target: { agentId: current.agentId, operationId: current.operationId, interactionSessionId: "chat-a",
      timelineEpoch: "timeline-a", afterTurnSequence: "3" },
    backendId: "local", observation: chatConversation("4"), durationMs: expect.any(Number), exitCode: 0 });
  expect(observeRun.mock.calls.map(([query]) => query.operationId)).toEqual(Array(3).fill(current.operationId));
});

test("an exact Session a Chat runtime runs in waits for its agent's next finished turn", async () => {
  const findChatAgent = vi.fn(async () => ({ agentId: "agent-a" }));
  const { result, querySession } = observe([snapshot()], {
    localBackend: async () => chatBackend, findChatAgent,
    listRuns: async () => ({ page: { runs: [chatRun], nextCursor: null } }),
    observeRun: sequence(["3", "3", "4"].map(chatConversation)),
  });
  expect(await result).toMatchObject({ state: "completed", exitCode: 0, backendId: "local",
    target: { agentId: "agent-a", operationId: "spawn-a", afterTurnSequence: "3" },
    observation: { turnCompletedSequence: "4" } });
  expect(findChatAgent).toHaveBeenCalledExactlyOnceWith({ sessionId: "session-1", workspaceId: "workspace-1" },
    { backend: chatBackend, deadlineMs: 2000 });
  expect(querySession).toHaveBeenCalledTimes(1);
});

// The beginning of an Agent ID only the backend's Run records name (#2924).
test.each([
  ["waits for the one Run it fits", ["970661a0"],
    { state: "completed", target: { agentId: `agent-970661a0${"0".repeat(24)}` }, observation: { turnCompletedSequence: "4" } }],
  ["names each Run it fits whole, as --json carries the message too", ["970661a0", "970661ff"], undefined],
])("dure wait on an ID beginning %s", async (_, heads, expected) => {
  const run = (head) => ({ ...chatRun, agentId: `agent-${head.padEnd(32, "0")}`, operationId: `spawn-${head.padEnd(32, "0")}` });
  const listRuns = vi.fn(async ({ cursor }) => ({ page: { runs: cursor ? heads.map(run) : [], nextCursor: null } }));
  const { result } = observe([], { args: ["970661"], registry: { state: "available", agents: [] },
    runBackend: async () => chatBackend, listRuns, observeRun: sequence(["3", "3", "4"].map(chatConversation)) });
  expect(await result).toMatchObject(expected ?? { exitCode: 2, error: { code: "wait_arguments_invalid",
    message: expect.stringMatching(new RegExp(`^2 Runs match 970661\\. Retry with one of them:\n[^]*dure wait agent-970661a0${"0".repeat(24)}\n` +
      `[^]*dure wait agent-970661ff${"0".repeat(24)}\n`)) } });
  // The page after the beginning is read within the wait's request deadline, as the first one.
  expect(listRuns.mock.calls.map(([{ selector, cursor, deadlineMs }]) => [selector, cursor, deadlineMs]))
    .toEqual([["970661", undefined, 2500], [undefined, "spawn-970661", 2500]]);
});

test("dure wait on an ID beginning keeps the backend's code when the page after it cannot be read", async () => {
  const listRuns = vi.fn(async ({ cursor }) => (cursor ? { error: { code: "runs_response_invalid" } }
    : { page: { runs: [], nextCursor: null } }));
  const { result } = observe([], { args: ["970661"], registry: { state: "available", agents: [] },
    runBackend: async () => chatBackend, listRuns });
  expect(await result).toMatchObject({ error: { code: "runs_response_invalid",
    message: "The backend's Run records are unavailable." } });
});

test("a terminal Session's baseline is read before the backend says it runs no Chat runtime", async () => {
  let readsBefore;
  const findChatAgent = vi.fn(async () => {
    readsBefore = querySession.mock.calls.length;
    return { agentId: null };
  });
  const { result, querySession } = observe([snapshot(), snapshot({ count: "1", revision: "2" })],
    { localBackend: async () => chatBackend, findChatAgent });
  expect(await result).toMatchObject({ state: "completed", target: { afterTurn: "0" }, observation: { turnCompletedCount: "1" } });
  expect(readsBefore).toBe(1);
  expect(findChatAgent).toHaveBeenCalledTimes(1);
});

test("a wait its Host cannot answer says that the backend did not say whether a Chat runtime runs there", async () => {
  const silent = snapshot();
  silent.session.runtime.agentRuntimeState = null;
  const { result } = observe([silent], { localBackend: async () => chatBackend,
    findChatAgent: async () => ({ error: { code: "backend_transport_timeout" } }) });
  expect(await result).toMatchObject({ exitCode: 2, error: { code: "wait_response_unavailable" },
    diagnostic: { reason: "response_observation_missing", chatRuntimeUnknown: "backend_transport_timeout" } });
});

test.each([
  ["no Chat runtime runs in", { findChatAgent: async () => ({ agentId: null }) }],
  ["the backend did not answer about", { findChatAgent: async () => ({ error: { code: "backend_transport_timeout" } }) }],
  ["no Run record names the Chat agent of", { findChatAgent: async () => ({ agentId: "agent-app" }) }],
  ["no local backend is recorded for", { localBackend: async () => null }],
])("an exact Session %s is read from its Host", async (_, adapters) => {
  const { result, querySession } = observe([snapshot(), snapshot({ count: "1", revision: "2" })], {
    localBackend: async () => chatBackend, findChatAgent: vi.fn(), observeRun: vi.fn(),
    listRuns: async () => ({ page: { runs: [], nextCursor: null } }), ...adapters,
  });
  const report = await result;
  expect(report).toMatchObject({ state: "completed", target: { sessionId: "session-1", afterTurn: "0" } });
  expect(report).not.toHaveProperty("backendId");
  expect(querySession).toHaveBeenCalledWith(expect.objectContaining({ action: "show", backend: undefined }));
});

test("a terminal's turn cursor resumes its Host's wait without asking about a Chat runtime", async () => {
  const findChatAgent = vi.fn();
  const { result } = observe([snapshot({ count: "1" })], { localBackend: async () => chatBackend, findChatAgent,
    args: ["session-1", "--workspace", "workspace-1", "--after-turn", "0", "--terminal-epoch", "terminal-1"] });
  expect(await result).toMatchObject({ state: "completed", target: { sessionId: "session-1", afterTurn: "0" } });
  expect(findChatAgent).not.toHaveBeenCalled();
});

test("the real CLI finds the Chat agent of an exact Session through this machine's recorded backend", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-wait-"));
  roots.push(root);
  // The Host's own row never names the Chat runtime; only the backend's does.
  const hmux = installHmuxStub(root, hmuxSession(1, { agentRuntimeState: null }));
  const { profile, socketPath } = managedLocalCatalog(root, chatCapabilities);
  const { server, requests } = localBackendServer(profile, ({ operation }) =>
    chatResults[operation] ?? { schemaVersion: 1, session: chatRow });
  await listen(server, socketPath);
  try {
    const result = await runSessionCliAsync(root, hmux, ["wait", "session-1", "--workspace", "workspace-1", "--timeout", "0", "--json"]);
    expect(result.status, result.stdout + result.stderr).toBe(124);
    expect(JSON.parse(result.stdout)).toMatchObject({ backendId: "local", error: { code: "wait_timeout" },
      target: { agentId: "agent-a", operationId: "spawn-a", afterTurnSequence: "3" }, observation: { turnCompletedSequence: "3" } });
    expect(requests.map((request) => request.operation)).toEqual(["sessions.show", "agent_spawn.list", "agent_spawn.status"]);
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
});

// Without --backend and DURE_BACKEND_PROFILE the Run records come from the default backend.
test.each([
  ["Agent ID on the default backend", ["agent-a"], ["agent_spawn.status"]],
  ["name on the default backend", ["a"], ["agent_spawn.status"]],
  // Its Host is read through the backend too, as for any Session.
  ["exact Session on a named backend", ["session-1", "--workspace", "workspace-1", "--backend", "remote-build"], ["sessions.show", "sessions.show"]],
])("the real CLI finds a chat-runtime Run by its %s without the app", (_, target, reads) => {
  const { root } = fixture();
  fs.unlinkSync(path.join(root, "agents.json"));
  const remote = installRemoteBackendFixture(root, [chatRow], { capabilities: chatCapabilities, results: chatResults });
  const result = spawnSync(process.execPath, [cli, "wait", ...target, "--timeout", "0", "--json"], {
    encoding: "utf8", timeout: 10000,
    env: {
      PATH: `${remote.bin}${path.delimiter}${process.env.PATH}`, HOME: root, DURE_HOME: root,
      DURE_APP_CHANNEL: "stable", HMUX_DISCOVERY_ROOT: path.join(root, "discovery"),
      DURE_BACKEND_KNOWN_HOSTS_FILE: remote.knownHostsFile,
      DURE_BACKEND_SSH_REFERENCE_PROFILE: "remote-build", DURE_SESSION_REQUEST_LOG: remote.requestLog,
    },
  });
  expect(result.status, result.stdout + result.stderr).toBe(124);
  expect(JSON.parse(result.stdout)).toMatchObject({
    subject: "response", state: "unknown", backendId: "remote-build", error: { code: "wait_timeout" },
    target: { agentId: "agent-a", operationId: "spawn-a", afterTurnSequence: "3" },
    observation: { turnCompletedSequence: "3" },
  });
  const requests = fs.readFileSync(remote.requestLog, "utf8").trim().split("\n").map(JSON.parse);
  expect(requests.map((request) => request.operation).sort()).toEqual(["agent_spawn.list", "agent_spawn.status", ...reads]);
});

test.each([
  [{ state: "let_go", reason: "person_prompt" }, "failed", 1],
  [{ state: "written" }, "completed", 0],
  [null, "unknown", 2],
])("a wait for a held send ends on its own terminal's answer %j", async (answer, state, exitCode) => {
  const held = snapshot({ runtime: { fresh_prompt: { state: "held" } } });
  const last = answer ? snapshot({ runtime: { fresh_prompt: answer } }) : { error: { code: "hmux_session_not_found" } };
  const { result, querySession } = observe([held, last], {
    args: ["session-1", "--workspace", "workspace-1", "--first-prompt", "terminal-1"],
  });
  const report = await result;
  expect(report).toMatchObject({ state, exitCode, firstPrompt: answer ?? { state: "unknown" } });
  expect(querySession).toHaveBeenCalledTimes(2);
  if (exitCode === 1) {
    expect(report.error.message).toContain("something was typed");
    expect(report.error.message).toContain("dure send session-1 --workspace workspace-1 --file");
  }
  if (exitCode === 2) expect(report.error.message).toContain("may not have received");
});

test("a second start cannot answer the first prompt wait", async () => {
  const { result } = observe([snapshot({ runtime: { fresh_prompt: { state: "written" } } })], {
    args: ["session-1", "--workspace", "workspace-1", "--first-prompt", "old"],
  });
  expect(await result).toMatchObject({ state: "unknown", firstPrompt: { state: "unknown" } });
});

test.each([
  [{ state: "let_go", reason: "agent_exited" }, "failed", 1],
  [{ state: "written" }, "completed", 0],
  [{ state: "unknown" }, "unknown", 2],
])("a held Run's wait ends with the first prompt %j without changing its receipt", async (answer, state, exitCode) => {
  const original = { operationId: "op-1", state: "prompt_delivery_uncertain", lastSequence: 1,
    plan: { agentId: "agent-1", request: { agentName: "worker" } } };
  const queryRun = sequence([{ receipt: original, firstPrompt: { state: "held" } }, { receipt: original, firstPrompt: answer }]);
  const { result } = observe([], { args: ["--operation-id", "op-1"], queryRun });
  expect(await result).toMatchObject({ state, exitCode, firstPrompt: answer, observation: original });
  expect(queryRun).toHaveBeenCalledTimes(2);
});

test("a delegated task with a lost first prompt ends without waiting for a result", async () => {
  const firstPrompt = { state: "let_go", reason: "agent_exited" };
  const queryTask = sequence([{ receipt: { status: "active", session: {sessionId: "worker", workspaceId: "project"},
    promptDelivery: { state: "failed", errorCode: "agent_exited" } }, firstPrompt }]);
  const { result } = observe([], { args: ["--task", "task.a", "--dispatch", "dispatch.a", "--generation", "7"], queryTask });
  expect(await result).toMatchObject({ state: "failed", exitCode: 1, firstPrompt, error: { code: "wait_task_start_failed" } });
  expect(queryTask).toHaveBeenCalledTimes(1);
});

test("a task wait ends on explicit unknown, not a missing answer", async () => {
  const receipt = { status: "active", session: { sessionId: "worker", workspaceId: "project" } };
  const queryTask = sequence([{ receipt, firstPrompt: { state: "held" } }, { receipt }, { receipt, firstPrompt: { state: "unknown" } }]);
  const { result } = observe([], { args: ["--task", "task.a", "--dispatch", "dispatch.a", "--generation", "7"], queryTask });
  expect(await result).toMatchObject({ state: "unknown", exitCode: 2, firstPrompt: { state: "unknown" } });
  expect(queryTask).toHaveBeenCalledTimes(3);
});

test("an exact Host can settle a wait after the backend lost the held answer", async () => {
  const { result } = observe([{
    ...snapshot({ runtime: { fresh_prompt: { state: "written" } } }), firstPrompt: { state: "unknown" },
  }], { args: ["session-1", "--workspace", "workspace-1", "--first-prompt", "terminal-1"] });
  expect(await result).toMatchObject({ state: "completed", exitCode: 0, firstPrompt: { state: "written" } });
});

const firstArgs = ["session-1", "--workspace", "workspace-1", "--first-prompt", "terminal-1"];
const taskArgs = ["--task", "task.a", "--dispatch", "dispatch.a", "--generation", "7"];
const slowRead = { error: { code: "backend_transport_timeout" } };

test("a held send survives a slow read and a missing answer", async () => {
  const state = (state) => snapshot({ runtime: { fresh_prompt: { state } } });
  const { result } = observe([state("held"), slowRead, snapshot(), state("written")], { args: firstArgs });
  expect(await result).toMatchObject({ exitCode: 0, firstPrompt: { state: "written" } });
});

test("a held wait that runs out of time never recommends a second send", async () => {
  const { result } = observe([snapshot({ runtime: { fresh_prompt: { state: "held" } } }), slowRead], { args: firstArgs });
  const report = await result;
  expect(report).toMatchObject({ exitCode: 124, firstPrompt: { state: "held" } });
  expect(JSON.stringify(report)).not.toContain("send it again");
});

test("a task completed after a second send wins over the earlier loss", async () => {
  const active = { status: "active", session: { sessionId: "worker", workspaceId: "project" } };
  const firstPrompt = { state: "let_go", reason: "person_prompt" };
  const queryTask = sequence([{ receipt: active, firstPrompt: { state: "held" } }, slowRead, { receipt: active },
    { receipt: { ...active, status: "completed" }, firstPrompt }]);
  expect(await observe([], { args: taskArgs, queryTask }).result)
    .toMatchObject({ exitCode: 0, state: "completed", firstPrompt });
});

test("a Run with a completed turn after a second send keeps the original prompt outcome", async () => {
  const receipt = succeededNativeReceipt({ sessionId: "session-1" });
  receipt.completed.pop();
  Object.assign(receipt.completed[1].evidence.session, hostGeneration());
  receipt.state = "prompt_delivery_uncertain";
  const firstPrompt = { state: "let_go", reason: "write_failed" };
  const queryRun = sequence([{ receipt, firstPrompt: { state: "held" } }, slowRead, { receipt }, { receipt, firstPrompt }]);
  const { result } = observe([snapshot({ count: "1" })], { args: ["--operation-id", receipt.operationId], queryRun });
  expect(await result).toMatchObject({ exitCode: 0, state: "completed", observation: receipt, firstPrompt });
  expect(queryRun).toHaveBeenCalledTimes(4);
});

test("a first prompt wait does not treat a later turn as a delivery answer", async () => {
  const { result } = observe([snapshot(), snapshot({ count: "1" }),
    snapshot({ count: "1", runtime: { fresh_prompt: { state: "let_go", reason: "person_prompt" } } })],
  { args: firstArgs });
  expect(await result).toMatchObject({ exitCode: 1, firstPrompt: { state: "let_go" } });
});

test.each([slowRead, { error: { code: "hmux_session_query_failed" } }])("the Run wait retries %j reading the turn after a second send", async unread => {
  const receipt = succeededNativeReceipt({ sessionId: "session-1" });
  receipt.completed.pop();
  Object.assign(receipt.completed[1].evidence.session, hostGeneration());
  receipt.state = "prompt_delivery_uncertain";
  const firstPrompt = { state: "let_go", reason: "person_prompt" };
  const queryRun = sequence([{ receipt, firstPrompt }]);
  const { result } = observe([unread, snapshot({ count: "1" })], { args: ["--operation-id", receipt.operationId], queryRun });
  expect(await result).toMatchObject({ exitCode: 0, firstPrompt });
});

test("a stale Session reading cannot prove the Run finished after a second send", async () => {
  const receipt = succeededNativeReceipt({ sessionId: "session-1" });
  receipt.completed.pop();
  Object.assign(receipt.completed[1].evidence.session, hostGeneration());
  receipt.state = "prompt_delivery_uncertain";
  const firstPrompt = { state: "let_go", reason: "write_failed" };
  const queryRun = sequence([{ receipt, firstPrompt }]);
  const stale = snapshot({ count: "1" });
  stale.session.liveness.exactGeneration = false;
  const { result } = observe([stale], { args: ["--operation-id", receipt.operationId], queryRun });
  expect(await result).toMatchObject({ exitCode: 1, firstPrompt });
});

test.each(["task", "run"])("a %s wait sees the first turn through after a second send", async (subject) => {
  const firstPrompt = { state: "let_go", reason: "person_prompt" };
  const task = subject === "task";
  const receipt = task ? { status: "active", session: { sessionId: "worker", workspaceId: "project" } }
    : { operationId: "op", state: "prompt_delivery_uncertain", lastSequence: 1, plan: { agentId: "worker" } };
  const args = task ? taskArgs : ["--operation-id", "op"];
  const query = () => sequence([{ receipt, firstPrompt, settlement: { state: "working" } },
    { receipt: task ? { ...receipt, status: "completed" } : receipt, firstPrompt, settlement: { state: "turn_completed" } }]);
  const read = query();
  const context = { queryRun: read, queryTask: read, pause: async () => {} };
  const output = vi.fn();
  expect(await runWaitCommand(args, { resolveContext: async () => context, output })).toBe(0);
  expect(read).toHaveBeenCalledTimes(2);
  expect(output.mock.calls[0][0]).toContain("may belong to");
  expect(output.mock.calls[0][0]).not.toContain("send it again");
  expect(await observe([], { args, queryRun: query(), queryTask: query() }).result)
    .toMatchObject({ state: "completed", firstPrompt });
});

test.each([
  [{ state: "written" }, 0],
  [{ state: "let_go", reason: "write_failed" }, 1],
])("a missing Session can still have the remembered first prompt answer %o", async (firstPrompt, exitCode) => {
  const backend = { profile: { id: "local", transport: { kind: "local" }, expected: { capabilities: ["agent_spawn.first_prompt.v1"] } } };
  const requestBackend = vi.fn(async () => ({ result: { schemaVersion: 1, firstPrompt,
    session: { session_id: "session-1", workspace_id: "workspace-1", terminal_epoch: "terminal-1" } } }));
  expect(await observe([], { args: firstArgs, querySession: collectSessionQuery, backend, requestBackend }).result)
    .toMatchObject({ exitCode, firstPrompt });
  expect(requestBackend).toHaveBeenCalledTimes(1);
});

test.each(["input_required", "approval_required", "exited"])("a run wait reports %s after the loss", async (state) => {
  const receipt = { operationId: "op", plan: { agentId: "worker" }, state: "prompt_delivery_uncertain" };
  const firstPrompt = { state: "let_go", reason: "write_failed" };
  const queryRun = sequence([{ receipt, firstPrompt, settlement: { state: "working" } }, { receipt, firstPrompt, settlement: { state } }]);
  const report = await observe([], { args: ["--operation-id", "op"], queryRun }).result;
  expect(queryRun).toHaveBeenCalledTimes(2);
  expect(report).toMatchObject({ firstPrompt, error: { code: state === "exited" ? "wait_response_exited" : "wait_response_attention_required" } });
  expect(report.error.message).not.toContain("send it again");
});

test("a held Run at sign-in needs the person's action immediately", async () => {
  const receipt = { operationId: "op", state: "prompt_delivery_uncertain", lastSequence: 1,
    completed: [], recovery: { error_code: "agent_spawn_prompt_behind_login" }, plan: { agentId: "worker" } };
  for (const state of ["input_required", "working", "unavailable", undefined]) {
    const queryRun = sequence([{ receipt, firstPrompt: { state: "held" }, settlement: state && { state } }]);
    const report = await observe([], { args: ["--operation-id", "op"], queryRun }).result;
    expect(report).toMatchObject({ exitCode: 2, error: { code: "wait_operation_action_required" } });
    expect(report.error.message).toMatch(/sign[ -]?in|signed in/i);
    expect(queryRun).toHaveBeenCalledTimes(1);
  }
});

test("a finished turn without workflow done leaves a delegated task incomplete", async () => {
  const firstPrompt = { state: "let_go", reason: "write_failed" };
  const queryTask = sequence(["unavailable", "working", "turn_completed"].map(state => ({
    receipt: { status: "active" }, firstPrompt, settlement: { state },
  })));
  const report = await observe([], { args: taskArgs, queryTask }).result;
  expect(queryTask).toHaveBeenCalledTimes(3);
  expect(report).toMatchObject({ firstPrompt, exitCode: 2, error: { code: "wait_task_incomplete" } });
  expect(report.error.message).not.toContain("send");
});

test("a resumed Run follows the new terminal without assigning it the original prompt", async () => {
  const receipt = { operationId: "op", state: "prompt_delivery_uncertain", lastSequence: 1 };
  const backend = { profile: { id: "local", expected: { capabilities: ["agent_spawn.first_prompt.v1"] } } };
  const requestBackend = sequence(["unavailable", "working", "turn_completed"].map(state => ({
    result: { schemaVersion: 1, receipt, firstPrompt: { state: "unknown", settlement: { state } } },
  })));
  const queryRun = async ({ requestBackend }) =>
    (await requestBackend(backend.profile, { operation: "agent_spawn.status", requiredCapabilities: [] })).result;
  const report = await observe([], { args: ["--operation-id", "op"], backend, queryRun, requestBackend }).result;
  expect(report).toMatchObject({ state: "completed", firstPrompt: { state: "unknown" } });
  expect(requestBackend).toHaveBeenCalledTimes(3);
});

test("one unread Host cannot settle a held send", async () => {
  const { result } = observe([{ error: { code: "hmux_session_query_failed" } },
    snapshot({ runtime: { fresh_prompt: { state: "written" } } })], { args: firstArgs });
  expect(await result).toMatchObject({ exitCode: 0, firstPrompt: { state: "written" } });
});

test("a Host that already exited cannot keep a held send waiting", async () => {
  const { result } = observe([{ error: { code: "hmux_session_exited" } }], { args: firstArgs });
  expect(await result).toMatchObject({ exitCode: 2, firstPrompt: { state: "unknown" } });
});

test.each([
  { error: { code: "backend_transport_remote_error", remoteCode: "hmux_session_not_found" } },
  { error: { code: "backend_transport_remote_error", remoteCode: "hmux_session_exited" } },
  snapshot({ session: { lifecycle: "exited", health: "exited", agentRuntimeState: null } }),
])("a gone Host with no remembered answer settles a held prompt", async ended => {
  const unread = { error: { code: "backend_transport_remote_error", remoteCode: "hmux_session_query_failed" } };
  const { result, querySession } = observe([unread, ended], { args: firstArgs });
  expect(await result).toMatchObject({ exitCode: 2, firstPrompt: { state: "unknown" } });
  expect(querySession).toHaveBeenCalledTimes(2);
});

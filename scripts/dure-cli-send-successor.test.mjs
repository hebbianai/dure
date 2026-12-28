import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it, vi } from "vitest";
import { runEnterCommand } from "../cli/lib/enter-command.mjs";
import { runSendCommand } from "../cli/lib/send-command.mjs";
import { hmuxSessionUnavailable, sessionExitedError, sessionUnavailableFailure } from "../cli/lib/send-target-session.mjs";
import { shortId } from "../cli/lib/short-id.mjs";
import { succeededNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";
import { runtimeOf } from "./fixtures/send-backend.mjs";
import {
  hmuxSession,
  installRemoteBackendFixture,
  writeRegistry,
} from "./lib/dure-session-test-fixture.mjs";

const SUCCESSOR = "runtime-native-successor";
const roots = [];
afterEach(() => {
  vi.restoreAllMocks();
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

/** The backend's projection of an Agent whose binding now names `current`, as
 * a `dure runs switch-account` or restart leaves it before the app re-projects
 * the registry. */
function agentRuntime(plan, session, current) {
  return { schemaVersion: 1, state: "stable", receipt: { schemaVersion: 1,
    agentId: plan.agentId, selectionRevision: 2, providerId: plan.request.providerId,
    executionProfile: plan.request.executionProfile, permissionMode: plan.request.permissionMode,
    authority: { interactionProfile: "native_cli", authority: {
      ...session, sessionId: current, runtimeWorkspaceId: plan.workspaceId,
      binding: { agentId: plan.agentId, sessionId: current, runtimeKindId: "runtime.hmux" },
    } } }, projectionContext: { schemaVersion: 1, identity: { kind: "registered" },
      agent: { agentId: plan.agentId, providerId: plan.request.providerId, workspaceId: plan.workspaceId },
      workspace: { workspaceId: plan.workspaceId, projectId: plan.authority.projectId, rootPath: "/repo" },
      project: { projectId: plan.authority.projectId, rootPath: "/repo" } } };
}

const HOST_REFUSED = "connect to Hmux Host failed: Connection refused (os error 61)";

/** A registry Agent `lead` on `conversation-1`, beside `others`, whose
 * registered Session answers input as `predecessor` says, an hmux stub that
 * knows the live successor, and an SSH backend stub whose Agent projection
 * names `current`, or is `runtime(agentId)` (runtimeOf) when given. The
 * successor's agent does what `successorState` says, when given. */
function fixture({ predecessor = "exited", current = SUCCESSOR, backendDown = false, others = [], runtime, successorState } = {}) {
  const root = mkdtempSync(join(tmpdir(), "dure-send-successor-"));
  roots.push(root);
  const receipt = succeededNativeReceipt();
  const plan = receipt.plan;
  const session = receipt.completed.find((stage) => stage.stage === "runtime_launch").evidence.session;
  const { sessionId, workspaceId, runnerPrincipal, runnerInstance, channelEpoch, hostInstanceId, terminalEpoch } = session;
  writeRegistry(root, [{ id: plan.agentId, name: "lead", displayName: "lead", project: "fixture", sessionId, kind: "pty",
    conversationId: "conversation-1",
    runtimeBinding: { runtime: "hmux_managed_v1", source: "local", hostId: "local", sessionId, workspaceId,
      stopFence: { runnerPrincipal, runnerInstance, channelEpoch, hostInstanceId, terminalEpoch } } }, ...others]);
  const successor = hmuxSession(1, { session_id: SUCCESSOR, workspace_id: plan.workspaceId,
    ...(successorState ? { agentRuntimeState: { terminal_epoch: "terminal-1", observed_through_output_seq: "11", revision: "3",
      turn_completed_count: "1", lifecycle: "running", activity: "working", attention: "none", attention_id: null,
      source: "provider_event", ...successorState } } : {}) });
  const refusal = {
    exited: { code: "hmux_session_exited", message: "An exited Hmux session can only be inspected", deliveryState: "not_written" },
    // A Host gone without recording an exit: its socket refuses the connection.
    unreachable: { code: "hmux_endpoint_unavailable", message: HOST_REFUSED, deliveryState: "not_written" },
    unreachableUnknown: { code: "hmux_endpoint_unavailable", message: HOST_REFUSED, deliveryState: "unknown" },
    draft: { code: "hmux_input_draft_pending", message: "Unsubmitted user input remains", deliveryState: "not_written" },
    unknown: { code: "hmux_session_exited", message: "Hmux session exited during input", deliveryState: "unknown" },
  }[predecessor];
  const calls = join(root, "hmux-calls.jsonl");
  writeFileSync(calls, "");
  const hmux = join(root, "hmux.mjs");
  writeFileSync(hmux, `#!/usr/bin/env node
import { appendFileSync } from "node:fs";
const args = process.argv.slice(2);
appendFileSync(${JSON.stringify(calls)}, JSON.stringify(args) + "\\n");
const value = (flag) => args[args.indexOf(flag) + 1];
if (args.includes("capabilities")) {
  console.log(JSON.stringify({ schemaVersion: 2, capabilities: ["semantic_command_input_v1", "semantic_key_input_v1", "draft_guarded_command_input_v1", "draft_guarded_over_draft_command_input_v1"] }));
} else if (args.includes("show")) {
  if (value("show") !== ${JSON.stringify(SUCCESSOR)}) process.exit(3);
  console.log(JSON.stringify(${JSON.stringify(successor)}));
} else if (args.includes("command-input")) {
  const refusal = ${JSON.stringify(refusal ?? null)};
  if (refusal && value("--target") === ${JSON.stringify(sessionId)}) {
    console.log(JSON.stringify({ schemaVersion: 1, ok: false, error: refusal }));
    process.exit(1);
  }
  const atomic = args.includes("--draft-guard-wait-ms");
  const submit = args.includes("--submit");
  console.log(JSON.stringify({ schemaVersion: 1, ok: true, receipt: {
    terminalEpoch: JSON.parse(value("--expected-fence-json")).terminal_epoch,
    text: { recordId: "1", state: "written_to_pty" },
    submit: submit ? { recordId: atomic ? "1" : "2", state: "written_to_pty" } : null,
    ...(atomic ? { atomic: true } : {}) } }));
} else process.exit(72);
`);
  chmodSync(hmux, 0o700);
  const remote = installRemoteBackendFixture(root, [], {
    fail: backendDown,
    capabilities: ["sessions.list", "sessions.show", "agent_runtime.projection.inspect"],
    results: { "agent_runtime.projection.inspect": runtime ? runtime(plan.agentId) : agentRuntime(plan, session, current) },
  });
  const environment = {
    PATH: `${remote.bin}:${process.env.PATH}`,
    DURE_BACKEND_KNOWN_HOSTS_FILE: remote.knownHostsFile,
    DURE_BACKEND_SSH_REFERENCE_PROFILE: "remote-build",
    DURE_SESSION_REQUEST_LOG: remote.requestLog,
  };
  const lines = (file) => existsSync(file)
    ? readFileSync(file, "utf8").trim().split("\n").filter(Boolean).map((line) => JSON.parse(line))
    : [];
  return {
    plan, sessionId, workspaceId,
    // runSessionCli adds a Session lookup deadline. This send addresses the listed agent.
    send: (args, extra = {}) => spawnSync(process.execPath,
      [fileURLToPath(new URL("../cli/dure.mjs", import.meta.url)), "send", "lead", ...args], {
        encoding: "utf8", env: { DURE_APP_CHANNEL: "stable", DURE_HOME: root, DURE_HMUX_BIN: hmux, ...environment, ...extra },
      }),
    inputs: () => lines(calls).filter((args) => args.includes("command-input")),
    backendRequests: () => lines(remote.requestLog),
  };
}

const after = (args, flag) => args.slice(args.indexOf(flag));

// Text names a Session by its short ID (#2924).
const short = shortId;

/** What the refusal says about the registered Session `sessionId`. */
const refusedSession = {
  exited: (sessionId) => `fixture/lead matched Session ${short(sessionId)}, which has exited. Nothing was sent.`,
  unreachable: (sessionId) => `fixture/lead matched Session ${short(sessionId)}, which can't be reached ` +
    `through its Hmux Host (${HOST_REFUSED}). Nothing was sent.`,
};

describe.each(["exited", "unreachable"])("dure send <name> when the registered Session is %s", (predecessor) => {
  it.each([[[]], [["--no-enter", "--ignore-draft"]], [["--draft-wait", "4"]]])(
    "delivers to the Agent's current Session with the same options: %j",
    (options) => {
      const f = fixture({ predecessor });
      const result = f.send([...options, "--json", "hello"]);
      expect(result.status, result.stderr).toBe(0);
      expect(JSON.parse(result.stdout)).toMatchObject({ ok: true,
        target: { agentId: f.plan.agentId, sessionId: SUCCESSOR, workspaceId: f.plan.workspaceId } });
      expect(result.stderr).toBe(
        `lead now runs in Session ${SUCCESSOR} (workspace ${short(f.plan.workspaceId)}); the app's agent ` +
        `registry still lists ${short(f.sessionId)}. Sending to the current Session.\n`);
      const [first, second, ...rest] = f.inputs();
      expect(rest).toEqual([]);
      expect(first[first.indexOf("--target") + 1]).toBe(f.sessionId);
      expect(second[second.indexOf("--target") + 1]).toBe(SUCCESSOR);
      expect(second[second.indexOf("--workspace") + 1]).toBe(f.plan.workspaceId);
      // The successor's fence comes from the successor, not from the registry.
      expect(JSON.parse(second[second.indexOf("--expected-fence-json") + 1]))
        .toMatchObject({ session_id: SUCCESSOR, terminal_epoch: "terminal-1", runner_instance: "runner-1" });
      expect(after(second, "--text")).toEqual(after(first, "--text"));
      expect(f.backendRequests()).toEqual([
        expect.objectContaining({ operation: "agent_runtime.projection.inspect" }),
      ]);
    },
  );

  it.each([
    ["still binds the Agent to it", { current: "registered" }],
    ["has closed the Agent", { runtime: (agentId) => runtimeOf(agentId, { state: "closed" }) }],
    ["runs no such Agent", { runtime: (agentId) => runtimeOf(agentId) }],
  ])("names the registration, and what can be selected next, when the backend %s", (_case, backend) => {
    const f = fixture({ predecessor });
    const run = fixture({ predecessor, ...backend, current: backend.current ? f.sessionId : SUCCESSOR });
    const result = run.send(["--json", "hello"]);
    expect(result.status).not.toBe(0);
    expect(result.stderr).toBe(`${refusedSession[predecessor](run.sessionId)}\n` +
      "Find a live Agent with: dure ls --alive\n");
    expect(JSON.parse(result.stdout).error).toMatchObject({ code: `dure_send_session_${predecessor}`,
      deliveryState: "not_sent" });
    expect(run.inputs()).toHaveLength(1);
    expect(run.backendRequests()).toEqual([expect.objectContaining({ operation: "agent_runtime.projection.inspect" })]);
  });

  it("says its backend could not be read, not that the Agent is gone, when the backend is offline", () => {
    const run = fixture({ predecessor, backendDown: true });
    const result = run.send(["--json", "hello"]);
    expect(result.status).not.toBe(0);
    const [matched, why, ...rest] = result.stderr.trimEnd().split("\n");
    expect(matched).toBe(refusedSession[predecessor](run.sessionId));
    expect(why).toMatch(/^Dure could not ask its backend where it runs now \([a-z_]+\)\. Send again once the backend answers\.$/);
    expect(rest).toEqual([]);
    expect(JSON.parse(result.stdout).error).toMatchObject({ code: "dure_send_target_unreadable", deliveryState: "not_sent",
      cause: { code: why.match(/\(([a-z_]+)\)/)[1] } });
    expect(run.inputs()).toHaveLength(1);
  });

  it.each([
    ["dormant, naming its wake", { interactionProfile: "native_cli", state: "dormant" },
      (agentId) => "Its backend has it dormant. Wake it with dure runtime wake " +
        `${agentId} --operation-id sleep-1 --expected-revision 2 --backend remote-build, then send again.`],
    ["restarting, saying it goes on by itself", { interactionProfile: "native_cli", state: "restarting" },
      (agentId) => "Its backend has it transitioning:source_stopped. This Agent is restarting (operation sleep-1) " +
        `and goes on by itself. Try again in a few seconds; dure runtime get ${agentId} shows when it runs.`],
    ["in a chat, which the list does not show yet", { interactionProfile: "structured_protocol" },
      (agentId) => "Its backend runs it in a chat now, which the app's list does not show yet. Send to that " +
        `conversation with dure send ${agentId} --backend remote-build.`],
    // A send to its conversation wakes it there; a terminal wake would not reach it.
    ["dormant in a chat, naming the send that wakes it there", { interactionProfile: "structured_protocol", state: "dormant" },
      (agentId) => "Its backend runs it in a chat now, which the app's list does not show yet. Send to that " +
        `conversation with dure send ${agentId} --backend remote-build.`],
  ])("sends nothing and says so when the backend has the Agent %s", (_case, state, line) => {
    const run = fixture({ predecessor, runtime: (agentId) => runtimeOf(agentId, state) });
    const result = run.send(["--json", "hello"]);
    expect(result.status).not.toBe(0);
    expect(result.stderr).toBe(`${refusedSession[predecessor](run.sessionId)}\n${line(run.plan.agentId)}\n`);
    expect(JSON.parse(result.stdout).error).toMatchObject({ code: "dure_send_target_unavailable", deliveryState: "not_sent" });
    expect(run.inputs()).toHaveLength(1);
    expect(run.backendRequests().map((request) => request.operation)).toEqual(["agent_runtime.projection.inspect"]);
  });

  it("names an Agent the app's list records on the same conversation, before similar names", () => {
    const agent = (id, name, conversationId) => ({ id: `agent-${id}`, name, displayName: name, project: "fixture",
      sessionId: `session-${id}`, kind: "pty", ...(conversationId ? { conversationId } : {}) });
    // The backend confirms that no other Session runs the Agent.
    const f = fixture({ predecessor, runtime: (agentId) => runtimeOf(agentId, { state: "closed" }), others: [
      agent("continued", "claude-1", "conversation-1"), agent("named", "lead-2"), agent("other", "docs", "conversation-2")] });
    const result = f.send(["--json", "hello"]);
    expect(result.status).not.toBe(0);
    expect(result.stderr).toBe(`${refusedSession[predecessor](f.sessionId)}\n` +
      "Agents with the same conversation: fixture/claude-1\n" +
      "Agents with similar names: fixture/lead-2\n" +
      "Find a live Agent with: dure ls --alive\n");
    expect(JSON.parse(result.stdout).error).toMatchObject({
      code: `dure_send_session_${predecessor}`, deliveryState: "not_sent" });
    expect(f.inputs()).toHaveLength(1);
  });
});

describe("dure send <name> when its registered Session takes input or refuses it otherwise", () => {
  it("never asks the backend while the registered Session is live", () => {
    const f = fixture({ predecessor: "live" });
    const result = f.send(["--json", "hello"]);
    expect(result.status, result.stderr).toBe(0);
    expect(JSON.parse(result.stdout).target).toEqual({ agentId: f.plan.agentId, sessionId: f.sessionId, workspaceId: f.workspaceId });
    expect(result.stderr).toBe("");
    expect(f.inputs()).toHaveLength(1);
    expect(f.backendRequests()).toEqual([]);
  });

  it.each(["draft", "unknown", "unreachableUnknown"])("keeps a %s refusal on the registered Session", (predecessor) => {
    const f = fixture({ predecessor });
    const result = f.send(["hello"]);
    expect(result.status).not.toBe(0);
    expect(result.stderr).not.toContain("now runs in Session");
    expect(f.inputs()).toHaveLength(1);
    expect(f.backendRequests()).toEqual([]);
  });
});

describe("sessionUnavailableFailure", () => {
  const agent = (id, name, sessionId, conversationId) => ({ id, name, project: "app", sessionId, ...(conversationId ? { conversationId } : {}) });
  const target = agent("1", "android-release", "session-1");
  const registry = { agents: [target, agent("2", "android-release-2", "session-2"), agent("3", "docs", "session-3"), agent("4", "ios-release", "session-4")] };

  it("names Agents with similar names and the live listing", () => {
    const error = sessionExitedError("session-1");
    const failure = sessionUnavailableFailure(error, registry, target);
    expect(failure).toMatchObject({ code: "dure_send_session_exited", sessionId: "session-1", deliveryState: "not_sent" });
    expect(failure.message).toBe("app/android-release matched Session session-1, which has exited. Nothing was sent.\n" +
      "Agents with similar names: app/android-release-2, app/ios-release\nFind a live Agent with: dure ls --alive");
    expect(sessionUnavailableFailure(error, registry, "session-1").message).toBe(
      "Session session-1 has exited. Nothing was sent.\nFind a live Agent with: dure ls --alive");
    const other = new Error("other failure");
    expect(sessionUnavailableFailure(other, registry, target)).toBe(other);
  });

  it("names a Session whose Host can't be reached without saying it exited", () => {
    const error = hmuxSessionUnavailable("session-1", { code: "hmux_endpoint_unavailable", message: HOST_REFUSED, deliveryState: "not_written" });
    const failure = sessionUnavailableFailure(error, registry, "session-1");
    expect(failure).toMatchObject({ code: "dure_send_session_unreachable", sessionId: "session-1", deliveryState: "not_sent" });
    expect(failure.message).toBe(`Session session-1 can't be reached through its Hmux Host (${HOST_REFUSED}). ` +
      "Nothing was sent.\nFind a live Agent with: dure ls --alive");
    expect(failure.message).not.toContain("exited");
  });

  it("names an Agent on the same conversation once, ahead of similar names", () => {
    const own = { ...target, conversationId: "conversation-1" };
    const continued = agent("5", "android-release-new", "session-5", "conversation-1");
    const failure = sessionUnavailableFailure(sessionExitedError("session-1"), { agents: [own, continued, ...registry.agents.slice(1)] }, own);
    expect(failure.message.split("\n").slice(1, 3)).toEqual([
      "Agents with the same conversation: app/android-release-new",
      "Agents with similar names: app/android-release-2, app/ios-release"]);
  });

  it.each([
    ["Hmux's exit verdict", { code: "hmux_session_exited", deliveryState: "not_written" }, "dure_send_session_exited"],
    ["a Host that can't be reached", { code: "hmux_endpoint_unavailable", deliveryState: "not_written" }, "dure_send_session_unreachable"],
    ["a refusal that may have written", { code: "hmux_endpoint_unavailable", deliveryState: "unknown" }, undefined],
    ["another refusal", { code: "hmux_input_draft_pending", deliveryState: "not_written" }, undefined],
  ])("reads %s from Hmux", (_label, error, code) => {
    expect(hmuxSessionUnavailable("session-1", { message: "detail", ...error })?.code).toBe(code);
  });
});

/** Collaborators for runSendCommand that record what reached them. */
function collaborators({ agent, sendTracked, send,
  findSuccessor = vi.fn(async () => ({ current: { sessionId: SUCCESSOR, workspaceId: "workspace-2" } })),
  // No backend is configured, so an unregistered target stays an exact Session.
  targetBackend = async () => ({ error: { code: "backend_profiles_config_missing" } }) }) {
  const failures = [];
  return {
    parseOptions: (args) => ({ rest: args.filter((arg) => !arg.startsWith("--")), enter: true,
      json: args.includes("--json"), idempotencyKey: args.includes("--idempotency-key") ? "key-1" : undefined }),
    loadRegistry: () => ({ agents: typeof agent === "string" ? [] : [agent] }),
    send: send ?? vi.fn(),
    sendExactSession: vi.fn(async (sessionId, _text, opts) => ({ sessionId, workspaceId: opts.workspace, receipt: {} })),
    sendTracked,
    targetBackend,
    sendDelivery: vi.fn(async () => null),
    findSuccessor,
    fail: (message) => { failures.push(message); },
    failures,
  };
}

const registryAgent = { id: "agent-1", name: "lead", project: "fixture", sessionId: "session-1",
  runtimeBinding: { runtime: "hmux_managed_v1", source: "local", hostId: "local", sessionId: "session-1", workspaceId: "workspace-1" } };
const exited = sessionExitedError;
const durable = (sessionId, workspaceId) => ({ sessionId, workspaceId,
  receipt: { kind: "durable_message", interactionId: "message.1", receiptPath: "/private/message.1.json", deliveries: [] } });

describe("runSendCommand after the registered Session exited", () => {
  function quiet() {
    const stdout = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    const stderr = vi.spyOn(process.stderr, "write").mockImplementation(() => true);
    return { stdout: () => stdout.mock.calls.join(""), stderr: () => stderr.mock.calls.join("") };
  }

  it("sends the durable message to the Agent's current Session", async () => {
    const output = quiet();
    const sendTracked = vi.fn(async (target, _text, opts) => {
      if (target === registryAgent) throw exited("session-1");
      return durable(target, opts.workspace);
    });
    const c = collaborators({ agent: registryAgent, sendTracked });
    await runSendCommand(["lead", "--track", "--json", "hello"], c);
    expect(c.failures).toEqual([]);
    expect(sendTracked.mock.calls.map(([target, text, opts]) => [target === registryAgent ? "registry" : target, text, opts.workspace]))
      .toEqual([["registry", "hello", undefined], [SUCCESSOR, "hello", "workspace-2"]]);
    expect(c.sendExactSession).not.toHaveBeenCalled();
    expect(JSON.parse(output.stdout()).target).toEqual({ agentId: "agent-1", sessionId: SUCCESSOR, workspaceId: "workspace-2" });
    expect(output.stderr()).toContain(`lead now runs in Session ${SUCCESSOR} (workspace workspace-2)`);
  });

  it("sends the retry through the backend that runs the Agent, as the first try went", async () => {
    quiet();
    const placed = { profile: { id: "local", transport: { kind: "local" } } };
    const sendTracked = vi.fn(async (target, _text, opts) => {
      if (target === registryAgent) throw exited("session-1");
      return durable(target, opts.workspace);
    });
    const c = collaborators({ agent: registryAgent, sendTracked, targetBackend: vi.fn(async () => placed) });
    await runSendCommand(["lead", "--track", "--json", "hello"], c);
    expect(c.failures).toEqual([]);
    expect(c.targetBackend).toHaveBeenCalledWith(registryAgent);
    expect(c.targetBackend).not.toHaveBeenCalledWith(SUCCESSOR);
    expect(sendTracked.mock.calls.map((call) => [call[0] === registryAgent ? "registry" : call[0], call[3]]))
      .toEqual([["registry", placed], [SUCCESSOR, placed]]);
  });

  it("names the exited registration when there is no successor", async () => {
    quiet();
    const sendTracked = vi.fn(async () => { throw exited("session-1"); });
    const c = collaborators({ agent: registryAgent, sendTracked, findSuccessor: vi.fn(async () => null) });
    await runSendCommand(["lead", "--track", "hello"], c);
    expect(c.failures).toEqual(["fixture/lead matched Session session-1, which has exited. Nothing was sent.\nFind a live Agent with: dure ls --alive"]);
    expect(c.findSuccessor).toHaveBeenCalledTimes(1);
    expect(sendTracked).toHaveBeenCalledTimes(1);
  });

  it.each([
    ["could not be read", { error: { code: "backend_transport_unavailable", message: "the backend is unavailable" } },
      "dure_send_target_unreadable", "Dure could not ask its backend where it runs now (backend_transport_unavailable). " +
      "Send again once the backend answers."],
    ["has it dormant", { observation: runtimeOf("agent-1", { interactionProfile: "native_cli", state: "dormant" }),
      backendProfileId: "local" }, "dure_send_target_unavailable", "Its backend has it dormant. Wake it with dure " +
      "runtime wake agent-1 --operation-id sleep-1 --expected-revision 2 --backend local, then send again."],
  ])("sends the durable message nowhere else when the backend %s", async (_case, lookup, code, line) => {
    const output = quiet();
    const sendTracked = vi.fn(async () => { throw exited("session-1"); });
    const c = collaborators({ agent: registryAgent, sendTracked, findSuccessor: vi.fn(async () => lookup) });
    await runSendCommand(["lead", "--track", "--json", "hello"], c);
    expect(c.failures).toEqual([`fixture/lead matched Session session-1, which has exited. Nothing was sent.\n${line}`]);
    expect(JSON.parse(output.stdout()).error).toMatchObject({ code, deliveryState: "not_sent",
      ...(lookup.error ? { cause: lookup.error } : {}) });
    expect(c.findSuccessor).toHaveBeenCalledTimes(1);
    expect(sendTracked).toHaveBeenCalledTimes(1);
  });

  it.each([
    ["an unrelated tracked failure", registryAgent, Object.assign(new Error("context unavailable"), { code: "dure_send_context_unavailable" })],
    ["an unregistered Session target", "session-1", exited("session-1")],
  ])("does not look for a successor after %s", async (_label, agent, error) => {
    quiet();
    const sendTracked = vi.fn(async () => { throw error; });
    const c = collaborators({ agent, sendTracked });
    await runSendCommand(["lead", "--track", "hello"], c);
    expect(c.failures).toHaveLength(1);
    expect(c.findSuccessor).not.toHaveBeenCalled();
    expect(sendTracked).toHaveBeenCalledTimes(1);
  });

  it("does not follow an idempotent broker send", async () => {
    quiet();
    const send = vi.fn(async () => { throw exited("session-1"); });
    const c = collaborators({ agent: registryAgent, send });
    await runSendCommand(["lead", "--idempotency-key", "key-1", "hello"], c);
    expect(c.failures).toEqual(["fixture/lead matched Session session-1, which has exited. Nothing was sent.\nFind a live Agent with: dure ls --alive"]);
    expect(c.findSuccessor).not.toHaveBeenCalled();
    expect(c.sendExactSession).not.toHaveBeenCalled();
  });

  it("dure enter names the exited registration the same way", async () => {
    quiet();
    const send = vi.fn(async () => { throw exited("session-1"); });
    const c = collaborators({ agent: registryAgent, send, findSuccessor: vi.fn(async () => null) });
    await runEnterCommand(["lead"], c);
    expect(c.failures).toEqual(["fixture/lead matched Session session-1, which has exited. Nothing was sent.\nFind a live Agent with: dure ls --alive"]);
  });

  it("dure enter follows the Agent to its current Session, as dure send does", async () => {
    const output = quiet();
    const c = collaborators({ agent: registryAgent, send: vi.fn(async () => { throw exited("session-1"); }) });
    const { parseOptions } = c;
    c.parseOptions = (args) => ({ ...parseOptions(args), windowLabel: "main" });
    await runEnterCommand(["lead"], c);
    expect(c.failures).toEqual([]);
    // An exact Session takes no window label.
    expect(c.sendExactSession.mock.calls.map(([session, text, opts]) => [session, text, opts.workspace, opts.enter, opts.windowLabel]))
      .toEqual([[SUCCESSOR, "", "workspace-2", true, undefined]]);
    expect(output.stdout()).toContain("Sent Enter to fixture/lead");
  });
});

describe("dure send header through the CLI", () => {
  it("writes the header and --from label ahead of the text the Session receives", () => {
    const f = fixture({ predecessor: "live" });
    const result = f.send(["--from", "ci-bot", "--json", "hello"]);
    expect(result.status, result.stderr).toBe(0);
    const [input, ...rest] = f.inputs();
    expect(rest).toEqual([]);
    expect(input[input.indexOf("--text") + 1]).toBe("[dure send · unregistered · label ci-bot] hello");
  });

  it("names the registered Agent whose managed Session runs the CLI", () => {
    const f = fixture({ predecessor: "live" });
    const result = f.send(["--json", "hello"], { HMUX_SESSION_ID: f.sessionId, HMUX_WORKSPACE_ID: f.workspaceId });
    expect(result.status, result.stderr).toBe(0);
    const [input] = f.inputs();
    expect(input[input.indexOf("--text") + 1]).toBe("[dure send · from lead] hello");
  });

  it("sends a provider command exactly as written", () => {
    const f = fixture({ predecessor: "live" });
    const result = f.send(["--json", "/compact"], { HMUX_SESSION_ID: f.sessionId, HMUX_WORKSPACE_ID: f.workspaceId });
    expect(result.status, result.stderr).toBe(0);
    const [input] = f.inputs();
    expect(input[input.indexOf("--text") + 1]).toBe("/compact");
  });

  it.each([["working", 1], ["waiting", 0]])("reads the Session itself for a provider command: %s", (activity, status) => {
    const f = fixture({ successorState: { activity } });
    const result = f.send(["--json", "/compact"]);
    expect(result.status, result.stderr).toBe(status);
    const written = f.inputs().filter((args) => args.includes(SUCCESSOR));
    if (status === 0) return expect(written).toHaveLength(1);
    expect(written).toEqual([]);
    expect(JSON.parse(result.stdout).error).toMatchObject({ code: "dure_send_target_unavailable", deliveryState: "not_sent" });
  });

  it("refuses a missing sender name before any input", () => {
    const f = fixture({ predecessor: "live" });
    const result = f.send(["--from"]);
    expect(result.status).not.toBe(0);
    expect(result.stderr).toContain("--from requires a sender name");
    expect(f.inputs()).toEqual([]);
  });
});

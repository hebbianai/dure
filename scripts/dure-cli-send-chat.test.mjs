import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { chatAuthority, stableRuntimeObservation, terminalAuthority, unmanagedRuntimeObservation }
  from "./fixtures/agent-runtime-observations.mjs";
import { installRemoteBackendFixture, runSessionCli, writeRegistry } from "./lib/dure-session-test-fixture.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

const runtime = { runtimeGeneration: "runtime-1", providerEpoch: "epoch-1" };
const binding = { schemaVersion: 1, interactionSessionId: "interaction-1", agentId: "agent-chat-1",
  providerId: "claude", executionProfile: { kind: "ambient" }, providerConversationRef: null, runtime,
  timelineEpoch: "timeline-1", bindingRevision: 1, historyComplete: true, createdAtMs: 1, updatedAtMs: 2 };
const page = (activeTurn) => ({ schemaVersion: 1, read: { type: "page", page: { binding, rows: [], liveText: [],
  pendingRequests: [], activeTurn, latestFailure: null, recovery: null, goal: null,
  queuedInputs: { inputs: [], nextAfter: null }, finalCursor: { epoch: "timeline-1", sequence: 4 }, hasMore: false } } });
const chat = stableRuntimeObservation({ agentId: "agent-chat-1", authority: chatAuthority(binding) });
const INSPECT = "agent_runtime.projection.inspect";
const accepted = { schemaVersion: 1, receipt: { state: "accepted", providerReceipt: null,
  timelineCursor: { epoch: "timeline-1", sequence: 5 }, newlyPrepared: true, updatedAtMs: 3 } };

/** A chat Run `work-6` on the local backend and no running app: a computer
 * without the Dure app, where `dure run --runtime chat` started it. With
 * `registered`, the app's Agent list still holds it from when the app ran. */
function headlessChatRun({ activeTurn = null, results = {}, errors = {}, registered = false } = {}) {
  const root = mkdtempSync(join(tmpdir(), "dure-send-chat-"));
  roots.push(root);
  if (registered) {
    writeRegistry(root, [{ id: "agent-chat-1", name: "work-6", project: "fixture", sessionId: "agent-session-1",
      interactionProfile: { schemaVersion: 1, kind: "structured_protocol", backendProfileId: "local",
        interactionSessionId: "interaction-1" } }]);
  }
  const backend = installRemoteBackendFixture(root, [], {
    profileId: "local",
    capabilities: ["agent_spawn.list", INSPECT, "agent_conversation.read.v7",
      "agent_conversation.start_turn", "agent_conversation.steer_turn", "agent_conversation.enqueue_turn"],
    results: {
      "agent_spawn.list": { schemaVersion: 1, nextCursor: null, runs: [{ agentId: "agent-chat-1",
        operationId: "operation-1", name: "work-6", providerId: "claude", workspaceId: "workspace-1",
        projectId: "project-1", launchState: "succeeded", createdAtMs: 1, updatedAtMs: 2 }] },
      [INSPECT]: chat,
      "agent_conversation.read": page(activeTurn),
      "agent_conversation.start_turn": accepted,
      "agent_conversation.steer_turn": accepted,
      ...results,
    },
    errors,
  });
  const hmux = join(root, "no-hmux");
  const environment = {
    PATH: `${backend.bin}:${process.env.PATH}`,
    DURE_BACKEND_KNOWN_HOSTS_FILE: backend.knownHostsFile,
    DURE_BACKEND_SSH_REFERENCE_PROFILE: "local",
    DURE_SESSION_REQUEST_LOG: backend.requestLog,
  };
  return {
    send: (args) => runSessionCli(root, hmux, ["send", ...args], environment),
    enter: (args) => runSessionCli(root, hmux, ["enter", ...args], environment),
    requests: () => existsSync(backend.requestLog)
      ? readFileSync(backend.requestLog, "utf8").trim().split("\n").filter(Boolean).map((line) => JSON.parse(line))
      : [],
  };
}

const HEADER = "[dure send · unregistered] ";

describe("dure send to a chat Run without the Dure app (#1797)", () => {
  it.each(["work-6", "agent-chat-1", "operation-1"])("starts a turn in the conversation of %s", (selector) => {
    const run = headlessChatRun();
    const result = run.send([selector, "CI is red", "--json"]);
    expect(result.stderr).toBe("");
    expect(result.status).toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({ ok: true,
      target: { agentId: "agent-chat-1", sessionId: "interaction-1" },
      receipt: { kind: "structured_chat", delivery: "sent" } });
    const requests = run.requests();
    // The send reads the Agent's current conversation again, as for an Agent the app lists.
    expect(requests.map((request) => request.operation)).toEqual(["agent_spawn.list", INSPECT, INSPECT,
      "agent_conversation.read", "agent_conversation.start_turn"]);
    expect(requests[0].body.selector).toBe(selector);
    const start = requests.at(-1).body;
    expect(start).toMatchObject({ schemaVersion: 1, interactionSessionId: "interaction-1", runtime,
      input: `${HEADER}CI is red` });
    expect(start.turnId).not.toBe(start.clientMessageId);
  });

  it("steers the running turn and prints the chat receipt", () => {
    const run = headlessChatRun({ activeTurn: { turnId: "turn-7", clientMessageId: "message-7" } });
    const result = run.send(["work-6", "also fix the lint"]);
    expect(result.stderr).toBe("");
    expect(result.status).toBe(0);
    expect(result.stdout).toContain("work-6 chat · steered");
    const steer = run.requests().at(-1);
    expect(steer).toMatchObject({ operation: "agent_conversation.steer_turn",
      body: { turnId: "turn-7", input: `${HEADER}also fix the lint` } });
    expect(steer.body.clientMessageId).not.toBe("message-7");
  });

  it("reaches an Agent the app's list holds while the app is closed", () => {
    const run = headlessChatRun({ registered: true });
    const result = run.send(["work-6", "CI is red"]);
    expect(result.stderr).toBe("");
    expect(result.status).toBe(0);
    expect(result.stdout).toContain("fixture/work-6 chat · sent");
    expect(run.requests().map((request) => request.operation)).toEqual([INSPECT,
      "agent_conversation.read", "agent_conversation.start_turn"]);
  });

  it("refuses dure enter, which would start an empty turn", () => {
    const run = headlessChatRun({ registered: true });
    const result = run.enter(["work-6"]);
    expect(result.status).toBe(1);
    expect(result.stderr).toBe("Chat input must not be empty. Nothing was sent.\n");
    expect(run.requests()).toEqual([]);
  });

  it("refuses --track, which only a terminal Agent's inbox takes", () => {
    const run = headlessChatRun();
    const result = run.send(["work-6", "--track", "hello"]);
    expect(result.status).toBe(1);
    expect(result.stderr).toBe("work-6 is a chat Agent, which has no inbox for --track. Send without --track: " +
      "its conversation shows the message (dure transcript agent-chat-1). Nothing was sent.\n");
    expect(run.requests().map((request) => request.operation)).toEqual(["agent_spawn.list", INSPECT]);
  });

  it("says a chat Agent has no Session for --workspace", () => {
    const run = headlessChatRun();
    const result = run.send(["agent-chat-1", "--workspace", "workspace-1", "hello"]);
    expect(result.status).toBe(1);
    expect(result.stderr).toBe("work-6 is a chat Agent, which has no Session for --workspace to select. " +
      "Send without --workspace. Nothing was sent.\n");
  });

  it("leaves an Agent moved to its terminal to its Session, though it keeps its conversation", () => {
    const run = headlessChatRun({ results: {
      [INSPECT]: stableRuntimeObservation({ agentId: "agent-chat-1", authority: terminalAuthority }) } });
    const result = run.send(["work-6", "--track", "hello"]);
    expect(result.status).toBe(1);
    expect(result.stderr).not.toContain("chat Agent");
    expect(run.requests().map((request) => request.operation).slice(0, 2)).toEqual(["agent_spawn.list", INSPECT]);
    expect(run.requests().map((request) => request.operation)).not.toContain("agent_conversation.read");
  });

  it("keeps an unknown name an exact Session ID", () => {
    const run = headlessChatRun({ results: { "agent_spawn.list": { schemaVersion: 1, nextCursor: null, runs: [] },
      [INSPECT]: unmanagedRuntimeObservation("missing-recipient") } });
    const result = run.send(["missing-recipient", "hello"]);
    expect(result.status).toBe(1);
    expect(result.stderr).toContain("missing-recipient");
    expect(run.requests().map((request) => request.operation)).toEqual(["agent_spawn.list", INSPECT]);
  });
});

import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { CLIENT_OUTBOX_CAPABILITY, CLIENT_OUTBOX_RECIPIENT_BEGINNING_CAPABILITY } from "../cli/lib/client-outbox-send.mjs";
import { parseOpts } from "../cli/lib/cli-options.mjs";
import { runSendCommand } from "../cli/lib/send-command.mjs";
import { SendFailure } from "../cli/lib/send-failure.mjs";
import { readMessageTracking, sendTrackedMessage } from "../cli/lib/tracked-message.mjs";
import { refusal, runOf, sendBackend } from "./fixtures/send-backend.mjs";

// `dure send --backend PROFILE`: a tracked message to an Agent that backend's
// own records name. From an agent of this computer to a remote backend whose
// agents may message this computer's agents, it names the sender as that
// backend's `dure send --to-client` reaches it, and introduces the sender
// once that backend took the message (#1799). A send to an Agent that the
// app's list places on such a backend does the same (#2803). The message
// ends with the send that answers the sender from there, unless this
// computer takes no messages from there (#2807).

const homes = [];
afterEach(() => {
  vi.restoreAllMocks();
  for (const home of homes.splice(0)) fs.rmSync(home, { recursive: true, force: true });
});

function scratchHome() {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "dure-send-backend-"));
  homes.push(home);
  return { DURE_HOME: home };
}

const CALLER = { sessionId: "session-lead", workspaceId: "workspace-lead" };
const CALLER_ENV = { HMUX_SESSION_ID: CALLER.sessionId, HMUX_WORKSPACE_ID: CALLER.workspaceId };
const CLIENT = { clientId: "computer-0123456789", agentId: "agent-coordinator" };
const FROM_CLIENT = "[dure send · from agent-coordinator on client computer-0123456789]";
const ANSWER = "To answer it, run `dure send --to-client agent-coordinator --client computer-0123456789 <text>`.";
/** `text` as a message from CLIENT reads on the remote backend. */
const answerable = (text) => `${text}\n\n${ANSWER}`;

/** A backend whose `worker` (agent-term) runs in a terminal and `chatty`
 * (agent-chat) in Chat, each started by a Run. */
function headless(rest = {}) {
  return sendBackend({
    agents: { "agent-term": { interactionProfile: "native_cli", sessionId: "session-term", workspaceId: "workspace-term" } },
    runs: [runOf({ agentId: "agent-term", name: "worker", workspaceId: "workspace-term" }),
      runOf({ agentId: "agent-chat", name: "chatty" })],
    ...rest,
  });
}

/** `f` as the remote backend build-box, reached over SSH. */
function remote(f, capabilities = [CLIENT_OUTBOX_CAPABILITY]) {
  return { ...f.backend, profile: { ...f.backend.profile, id: "build-box",
    transport: { kind: "ssh", host: "build.example.test", port: 22, user: "dure" },
    expected: { capabilities: [...f.backend.profile.expected.capabilities, ...capabilities] } } };
}

const ACCEPTED = { sessionId: "session-term", workspaceId: "workspace-term",
  receipt: { kind: "durable_message", interactionId: "message.1", receiptPath: "/private/message.1.json", deliveries: [] } };
/** What the app reports for text it typed into an Agent's terminal. */
const TYPED = { sessionId: "session-term", workspaceId: "workspace-term", receipt: {} };

/** runSendCommand where `--backend` selects `named` (build-box over `f` by
 * default), the app's list holds `listed`, each Agent of it on `placed`,
 * this computer's backend names the calling agent `client`, and says whether
 * messages from the remote backend are on (`messagesOn`, undefined when it
 * can't say). */
async function command(args, { f = headless(), named = remote(f), environment = {}, client = CLIENT,
  sendTracked = vi.fn(async () => ACCEPTED), send = vi.fn(async () => TYPED), introduced = client,
  identify = vi.fn(async () => client),
  requestBackend = f.requestBackend, listed = [], placed = null, here = null, messagesOn = true, ownBackend, readSession } = {}) {
  const stdout = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
  const stderr = vi.spyOn(process.stderr, "write").mockImplementation(() => true);
  const failures = [];
  const c = {
    parseOptions: parseOpts, loadRegistry: vi.fn(() => ({ agents: listed })),
    resolveAgent: (registry, query) => registry.agents.find((agent) => agent.name === query) ?? query,
    send, sendExactSession: vi.fn(), sendTracked, sendDelivery: vi.fn(async () => null),
    targetBackend: vi.fn(async () => placed), callerBackend: async () => here,
    namedBackend: vi.fn(async () => named), identify, introduce: vi.fn(async () => introduced),
    messagesFrom: vi.fn(async () => messagesOn), requestBackend, fail: (message) => failures.push(message), environment,
    ...(ownBackend ? { ownBackend } : {}), ...(readSession ? { readSession } : {}),
  };
  await runSendCommand(args, c);
  return { ...c, named, failures, f, printed: stdout.mock.calls.join(""), warned: stderr.mock.calls.join("") };
}

const WORKER = { id: "agent-term", name: "worker",
  runtimeBinding: { sessionId: "session-term", workspaceId: "workspace-term" } };

function nothingSent(c) {
  expect(c.sendTracked).not.toHaveBeenCalled();
  expect(c.sendExactSession).not.toHaveBeenCalled();
  expect(c.send).not.toHaveBeenCalled();
  expect(c.f.writes()).toEqual([]);
  expect(c.introduce).not.toHaveBeenCalled();
}

describe("dure send --backend", () => {
  it("finds a terminal Agent in that backend's own records and sends it a tracked message there", async () => {
    const c = await command(["--backend", "build-box", "worker", "hello"]);
    expect(c.failures).toEqual([]);
    expect(c.namedBackend).toHaveBeenCalledWith("build-box");
    expect(c.loadRegistry).not.toHaveBeenCalled();
    expect(c.sendTracked).toHaveBeenCalledTimes(1);
    expect(c.sendTracked).toHaveBeenCalledWith(WORKER, "hello", expect.objectContaining({
      messageTitle: "[dure send · unregistered]" }), c.named);
    expect(c.sendExactSession).not.toHaveBeenCalled();
    expect(c.printed).toContain("Message accepted.\n");
  });

  it("sends a Chat agent tracked input through its conversation there, reading its Run's delivery there", async () => {
    const environment = scratchHome();
    const c = await command(["--backend", "build-box", "chatty", "--json", "hello"], { environment });
    expect(c.failures).toEqual([]);
    expect(c.sendDelivery).toHaveBeenCalledWith(expect.objectContaining({ id: "agent-chat", chat: true }), c.named);
    expect(c.sendTracked).not.toHaveBeenCalled();
    const [start] = c.f.writes();
    expect(start).toMatchObject({ operation: "agent_conversation.start_turn",
      body: { input: "[dure send · unregistered] hello" } });
    const { receipt } = JSON.parse(c.printed);
    expect(readMessageTracking(receipt.receiptPath)).toMatchObject({ backendId: "build-box", agentId: "agent-chat" });
  });

  it.each([[["--no-enter"], "--no-enter applies"], [["--idempotency-key", "key-1"], "--idempotency-key applies"],
    [["--window-label", "main"], "--window-label applies"]])(
    "refuses %j, which only untracked input has", async (flags, applies) => {
      const c = await command(["--backend", "build-box", "worker", ...flags, "hello"]);
      expect(c.failures).toEqual([`--backend sends a message that is always submitted and followed by its tracking ` +
        `file; ${applies} only to untracked input. Nothing was sent.`]);
      nothingSent(c);
    });

  it("sends nothing when the backend it names can't be used", async () => {
    const c = await command(["--backend", "nowhere", "worker", "hello"], {
      named: { error: Object.assign(new Error("No backend profile nowhere"), { code: "backend_profile_not_found" }) },
    });
    expect(c.failures).toEqual([expect.stringMatching(/^The backend cannot be used \(.+\): .+\. Nothing was sent\.$/)]);
    nothingSent(c);
  });

  it("reports that refusal with --json as a failure that sent nothing", async () => {
    const c = await command(["--backend", "nowhere", "--json", "worker", "hello"], {
      named: { error: Object.assign(new Error("No backend profile nowhere"), { code: "backend_profile_not_found" }) },
    });
    expect(JSON.parse(c.printed)).toMatchObject({ apiVersion: "dure.send/v1", ok: false,
      error: { code: "dure_send_backend_unavailable", deliveryState: "not_sent" } });
    expect(c.failures).toEqual([expect.stringMatching(/^The backend cannot be used \(.+\): .+\. Nothing was sent\.$/)]);
    nothingSent(c);
  });

  it("keeps the sender's own Session for its own backend, and introduces nobody", async () => {
    const f = headless();
    const c = await command(["--backend", "local", "worker", "hello"], { f, named: f.backend, environment: CALLER_ENV });
    expect(c.failures).toEqual([]);
    expect(c.identify).not.toHaveBeenCalled();
    expect(c.sendTracked.mock.calls[0][2].messageSender).toEqual({ session: CALLER, label: undefined, replaceKey: undefined });
    expect(c.introduce).not.toHaveBeenCalled();
  });
});

describe("dure send --backend from an agent of this computer to a remote backend", () => {
  it("names the sender as --to-client reaches it there, sends no Session of this computer, and introduces it once that " +
    "backend took the message", async () => {
    const c = await command(["--backend", "build-box", "worker", "--from", "release", "hello"], { environment: CALLER_ENV });
    expect(c.failures).toEqual([]);
    expect(c.identify).toHaveBeenCalledWith({ caller: { session: CALLER } });
    const opts = c.sendTracked.mock.calls[0][2];
    expect(opts.messageTitle).toBe("[dure send · from agent-coordinator on client computer-0123456789 · label release]");
    expect(c.sendTracked.mock.calls[0][1]).toBe(answerable("hello"));
    expect(opts.messageSender).toEqual({ label: "release", replaceKey: undefined });
    expect(c.introduce).toHaveBeenCalledWith({ profileId: "build-box", caller: { agentId: "agent-coordinator" } });
    expect(c.introduce.mock.invocationCallOrder[0]).toBeGreaterThan(c.sendTracked.mock.invocationCallOrder[0]);
    expect(c.warned).toBe("");
  });

  it("names the sender to a Chat agent there too, and introduces it once its conversation took the message", async () => {
    const c = await command(["--backend", "build-box", "chatty", "hello"], { environment: { ...CALLER_ENV, ...scratchHome() } });
    expect(c.failures).toEqual([]);
    expect(c.f.writes()[0].body.input).toBe(`${FROM_CLIENT} ${answerable("hello")}`);
    expect(c.introduce).toHaveBeenCalledWith({ profileId: "build-box", caller: { agentId: "agent-coordinator" } });
  });

  it("uses the app's sender after one unsuccessful client lookup on a remote send", async () => {
    const here = headless({ capabilities: ["client_link.v1"] });
    const c = await command(["--backend", "build-box", "worker", "hello"], {
      environment: CALLER_ENV, client: null, here: here.backend,
      listed: [{ id: "agent-local", name: "lead", sessionId: CALLER.sessionId }],
    });
    expect(c.failures).toEqual([]);
    expect(c.identify).toHaveBeenCalledTimes(1);
    expect(c.f.operations()).not.toContain("client_link.client");
    expect(c.sendTracked.mock.calls[0][2].messageTitle).toBe("[dure send · from lead]");
    expect(c.introduce).not.toHaveBeenCalled();
  });

  it("introduces nobody when that backend refused the message", async () => {
    const refused = Object.assign(new Error("The backend refused the message (orchestration_request_invalid). " +
      "Nothing was stored, so it is safe to send again once the cause is resolved."), { code: "message_submission_refused" });
    const c = await command(["--backend", "build-box", "worker", "hello"], { environment: CALLER_ENV,
      sendTracked: vi.fn(async () => { throw refused; }) });
    expect(c.failures).toEqual([expect.stringContaining("The backend refused the message")]);
    expect(c.introduce).not.toHaveBeenCalled();

    const chat = await command(["--backend", "build-box", "chatty", "hello"], { environment: { ...CALLER_ENV, ...scratchHome() },
      f: headless({ answers: { "agent_conversation.start_turn": refusal("agent_conversation_not_found") } }) });
    expect(chat.failures).toEqual(["The backend refused the message to agent-chat (agent_conversation_not_found). " +
      "Nothing was sent."]);
    expect(chat.introduce).not.toHaveBeenCalled();
  });

  it("names nobody this way and introduces nobody outside an agent, for a backend without a client outbox, or when " +
    "this computer's backend can't name the agent", async () => {
    for (const [options, asked] of [
      [{ environment: {} }, false],
      [{ environment: CALLER_ENV, named: remote(headless(), []) }, false],
      [{ environment: CALLER_ENV, client: null }, true],
    ]) {
      const c = await command(["--backend", "build-box", "worker", "hello"], options);
      expect(c.failures).toEqual([]);
      expect(c.identify).toHaveBeenCalledTimes(asked ? 1 : 0);
      const opts = c.sendTracked.mock.calls[0][2];
      // This fixture's own backend names no Run either, so nothing names the sender.
      expect(opts.messageTitle).toBe("[dure send · unregistered]");
      expect(c.sendTracked.mock.calls[0][1]).toBe("hello");
      expect(c.messagesFrom).not.toHaveBeenCalled();
      expect(opts.messageSender.session).toBeUndefined();
      expect(c.introduce).not.toHaveBeenCalled();
    }
  });

  it.each([["its Session", CALLER_ENV], ["its Agent ID", { ...CALLER_ENV, DURE_AGENT_ID: "agent-local" }]])(
    "never asks that backend about the sender's %s when a name selects several Agents there, and names --backend in " +
    "what it suggests", async (_case, environment) => {
      const live = (name) => ({ interactionProfile: "native_cli", sessionId: `session-${name}`, workspaceId: `workspace-${name}` });
      const f = headless({
        agents: { "agent-term": live("term"), "agent-two": live("two") },
        runs: [runOf({ agentId: "agent-term", name: "worker", workspaceId: "workspace-term" }),
          runOf({ agentId: "agent-two", name: "worker", workspaceId: "workspace-two" })],
      });
      const c = await command(["--backend", "build-box", "worker", "hello"], { f, environment });
      expect(c.failures).toEqual(["2 Runs match worker. Retry with one of them:\n" +
        "  worker\tqa\tstable\n    dure send --backend build-box agent-term\n" +
        "  worker\tqa\tstable\n    dure send --backend build-box agent-two\nNothing was sent."]);
      const asked = JSON.stringify(f.requests.map((request) => request.body));
      expect(asked).not.toContain("session-lead");
      expect(asked).not.toContain("agent-local");
      nothingSent(c);
    });

  it("refuses --backend without a profile ID", async () => {
    for (const args of [["worker", "--backend"], ["--backend", "--json", "worker", "hello"]]) {
      const c = await command(args);
      expect(c.failures).toEqual(["--backend requires a backend profile ID. Nothing was sent."]);
      expect(c.namedBackend).not.toHaveBeenCalled();
      nothingSent(c);
    }
  });

  it("introduces nobody when the outcome of the message is unknown", async () => {
    const unknown = Object.assign(new Error("Message submission outcome is unknown (backend_transport_timeout)."),
      { code: "message_submission_unknown", receiptPath: "/private/message.1.json" });
    const c = await command(["--backend", "build-box", "worker", "hello"], { environment: CALLER_ENV,
      sendTracked: vi.fn(async () => { throw unknown; }) });
    expect(c.failures).toEqual([expect.stringContaining("outcome is unknown")]);
    expect(c.introduce).not.toHaveBeenCalled();
  });

  it("does not revive a rejected Chat ID from a listed Run on a remote send", async () => {
    const here = sendBackend({ capabilities: ["client_link.v1"], runs: [runOf({ agentId: "agent-local", name: "lead" })] });
    const c = await command(["--backend", "build-box", "worker", "hello"], {
      client: null, here: here.backend, environment: { DURE_AGENT_ID: "agent-local" },
      listed: [{ id: "agent-local", name: "lead" }],
    });
    expect(c.sendTracked.mock.calls[0][2].messageTitle).toBe("[dure send · unregistered]");
    expect(c.identify).toHaveBeenCalledTimes(1);
    expect(c.introduce).not.toHaveBeenCalled();
  });

  it("names the sender by its Run name on this computer when it can't be named as a client", async () => {
    const f = headless();
    const here = sendBackend({ runs: [runOf({ agentId: "agent-local", name: "release-lead" })] });
    const c = await command(["--backend", "build-box", "worker", "hello"], {
      // This backend predates client_link. It cannot reject the Chat ID.
      f, identify: async () => undefined, here: here.backend, environment: { ...CALLER_ENV, DURE_AGENT_ID: "agent-local" },
      requestBackend: (profile, request) => (profile.id === "build-box" ? f : here).requestBackend(profile, request),
    });
    expect(c.failures).toEqual([]);
    const opts = c.sendTracked.mock.calls[0][2];
    expect(opts.messageTitle).toBe("[dure send · from release-lead]");
    expect(opts.messageSender).toEqual({ label: undefined, replaceKey: undefined });
    expect(here.operations()).toContain("agent_spawn.list");
    expect(JSON.stringify(f.requests)).not.toContain("agent-local");
    expect(c.introduce).not.toHaveBeenCalled();
  });

  it("names the sender as the app's list shows it, which --backend leaves out only for the target", async () => {
    const f = headless();
    const listed = [{ id: "agent-app", name: "codex-1", displayName: "Release QA", sessionId: CALLER.sessionId },
      { id: "agent-other", name: "worker", sessionId: "session-other" }];
    const c = await command(["--backend", "local", "worker", "hello"], { f, named: f.backend, environment: CALLER_ENV, listed });
    expect(c.failures).toEqual([]);
    expect(c.sendTracked).toHaveBeenCalledWith(WORKER, "hello", expect.objectContaining({
      messageTitle: "[dure send · from Release QA]" }), c.named);
  });

  it("says so on stderr, and still reports the message, when this computer's backend didn't record the " +
    "introduction", async () => {
    const c = await command(["--backend", "build-box", "worker", "hello"], { environment: CALLER_ENV, introduced: null });
    expect(c.failures).toEqual([]);
    expect(c.introduce).toHaveBeenCalledTimes(1);
    expect(c.warned).toContain("Sent, but this computer's backend didn't record that agent-coordinator wrote to " +
      "build-box: answers from there reach it only while consent there has scope any (dure profiles messages).");
    expect(c.printed).toContain("Message accepted.\n");
  });

  it("carries no Session of this computer in the request the remote backend gets", async () => {
    const environment = { ...CALLER_ENV, ...scratchHome() };
    const opened = [];
    const context = { target: { authority: { workspaceId: "workspace-term" } },
      coordinatorGrant: { participant: "participant-coordinator" }, interactionCapability: "capability-read",
      endpointFence: { endpointRef: "endpoint-term" } };
    const request = async (_backend, method, body) => {
      if (method === "dispatch.context.get.exact-session") return context;
      if (method === "interaction.message.open.exact-session") {
        opened.push(body);
        return { deliveries: [] };
      }
      throw new Error(`unexpected ${method}`);
    };
    const querySession = async ({ sessionId, workspaceId }) => ({ session: { sessionId, workspaceId,
      liveness: { state: "live", exactGeneration: true }, provider: { id: "codex" },
      runtime: { sessionClass: "managed", generation: { runnerPrincipal: "runner", terminalEpoch: "terminal-1" } } } });
    const sendTracked = vi.fn((agent, text, opts, backend) => sendTrackedMessage(
      { sessionId: agent.runtimeBinding.sessionId, workspaceId: agent.runtimeBinding.workspaceId }, text,
      { backend, title: opts.messageTitle, sender: opts.messageSender, environment, querySession, request }));
    const f = headless();
    const c = await command(["--backend", "build-box", "worker", "--from", "release", "hello"], {
      f, environment, sendTracked,
      named: remote(f, [CLIENT_OUTBOX_CAPABILITY, "orchestration.interaction.sender_v1"]),
    });
    expect(c.failures).toEqual([]);
    expect(opened).toHaveLength(1);
    expect(opened[0].sender).toEqual({ label: "release" });
    expect(opened[0].title).toBe("[dure send · from agent-coordinator on client computer-0123456789 · label release]");
    expect(opened[0].descriptionMarkdown).toBe(answerable("hello"));
    expect(opened[0].session.sessionId).toBe("session-term");
    for (const caller of [CALLER.sessionId, CALLER.workspaceId]) expect(JSON.stringify(opened[0])).not.toContain(caller);
  });

  it("refuses --replaces, which needs the backend to know the sending Agent", async () => {
    const c = await command(["--backend", "build-box", "worker", "--replaces", "status", "hello"], { environment: CALLER_ENV });
    expect(c.failures).toEqual(["--replaces needs the backend to know the sending Agent, and build-box does not run it. " +
      "Send without --replaces. Nothing was sent."]);
    expect(c.identify).not.toHaveBeenCalled();
    nothingSent(c);
  });
});

describe("dure send to an Agent the app's list places on a remote backend", () => {
  // The app's list places worker on build-box, beside the app's SSH Host.
  const LISTED = { id: "agent-term", name: "worker", project: "qa",
    runtimeBinding: { source: "ssh", hostId: "host-build", backendProfileId: "build-box",
      sessionId: "session-term", workspaceId: "workspace-term" } };

  function listedRemote(args, options = {}) {
    const f = options.f ?? headless();
    return command(args, { f, listed: [LISTED], placed: remote(f), environment: CALLER_ENV, ...options });
  }

  it("names the sender as --to-client reaches it there, and introduces it once its terminal took the text", async () => {
    const c = await listedRemote(["worker", "hello"]);
    expect(c.failures).toEqual([]);
    expect(c.namedBackend).not.toHaveBeenCalled();
    expect(c.targetBackend).toHaveBeenCalledWith(LISTED);
    expect(c.identify).toHaveBeenCalledWith({ caller: { session: CALLER } });
    expect(c.send).toHaveBeenCalledTimes(1);
    expect(c.send.mock.calls[0][1]).toBe(LISTED);
    expect(c.send.mock.calls[0][2]).toBe(`${FROM_CLIENT} ${answerable("hello")}`);
    expect(c.introduce).toHaveBeenCalledWith({ profileId: "build-box", caller: { agentId: "agent-coordinator" } });
    expect(c.introduce.mock.invocationCallOrder[0]).toBeGreaterThan(c.send.mock.invocationCallOrder[0]);
  });

  it("does the same for a tracked message, which carries no Session of this computer", async () => {
    const c = await listedRemote(["worker", "--track", "--from", "release", "hello"]);
    expect(c.failures).toEqual([]);
    const [agent, , opts, backend] = c.sendTracked.mock.calls[0];
    expect(agent).toBe(LISTED);
    expect(backend.profile.id).toBe("build-box");
    expect(c.sendTracked.mock.calls[0][1]).toBe(answerable("hello"));
    expect(opts.messageTitle).toBe("[dure send · from agent-coordinator on client computer-0123456789 · label release]");
    expect(opts.messageSender).toEqual({ label: "release", replaceKey: undefined });
    expect(c.introduce).toHaveBeenCalledWith({ profileId: "build-box", caller: { agentId: "agent-coordinator" } });
  });

  it("introduces nobody when its terminal took nothing", async () => {
    const c = await listedRemote(["worker", "hello"], {
      send: vi.fn(async () => { throw new SendFailure("hmux_input_refused", "The Host refused the input. Nothing was sent."); }),
    });
    expect(c.failures).toEqual(["The Host refused the input. Nothing was sent."]);
    expect(c.introduce).not.toHaveBeenCalled();
  });

  it("names the sender to a Chat agent there, and introduces it once its conversation took the message, not for a " +
    "draft", async () => {
    const chatty = { id: "agent-chat", name: "chatty", project: "qa", interactionProfile: { schemaVersion: 1,
      kind: "structured_protocol", backendProfileId: "build-box", interactionSessionId: "claude-chat-conversation" } };
    const environment = { ...CALLER_ENV, ...scratchHome() };
    const c = await listedRemote(["chatty", "hello"], { listed: [chatty], environment });
    expect(c.failures).toEqual([]);
    expect(c.f.writes()[0].body.input).toBe(`${FROM_CLIENT} ${answerable("hello")}`);
    expect(c.introduce).toHaveBeenCalledWith({ profileId: "build-box", caller: { agentId: "agent-coordinator" } });

    const draft = await listedRemote(["chatty", "--no-enter", "hello"], { listed: [chatty], environment });
    expect(draft.failures).toEqual([]);
    expect(draft.send.mock.calls[0][2]).toBe(`${FROM_CLIENT} ${answerable("hello")}`);
    expect(draft.send.mock.calls[0][3]).toBe(false);
    expect(draft.introduce).not.toHaveBeenCalled();
  });

  it("asks that backend whether a turn runs before a provider command, and names it in the wait", async () => {
    const readSession = vi.fn(async () => ({ sessionId: "session-term", provider: { id: "codex" },
      runtime: { agentRuntimeState: { lifecycle: "running", activity: "working" } } }));
    const c = await listedRemote(["worker", "/compact"], { readSession });
    expect(readSession.mock.calls[0][1].profile.id).toBe("build-box");
    expect(c.failures).toEqual(["Session session-term is in a turn, during which codex may drop /compact. " +
      "Send it again when the turn ends: dure wait session-term --backend build-box. Nothing was sent."]);
    expect(c.send).not.toHaveBeenCalled();
  });

  it("names nobody and introduces nobody for a provider command, which carries no header", async () => {
    const c = await listedRemote(["worker", "/compact"]);
    expect(c.failures).toEqual([]);
    expect(c.send.mock.calls[0][2]).toBe("/compact");
    expect(c.identify).not.toHaveBeenCalled();
    expect(c.introduce).not.toHaveBeenCalled();
  });

  it("refuses --replaces, which needs the backend to know the sending Agent", async () => {
    const c = await listedRemote(["worker", "--track", "--replaces", "status", "hello"]);
    expect(c.failures).toEqual(["--replaces needs the backend to know the sending Agent, and build-box does not run it. " +
      "Send without --replaces. Nothing was sent."]);
    nothingSent(c);
  });

  it("keeps the sender's own Session, and introduces nobody, for an Agent of this computer's own backend", async () => {
    const f = headless();
    const own = { ...LISTED, runtimeBinding: { source: "local", sessionId: "session-term", workspaceId: "workspace-term" } };
    const c = await command(["worker", "--track", "hello"], { f, listed: [own], placed: f.backend, environment: CALLER_ENV });
    expect(c.failures).toEqual([]);
    expect(c.identify).not.toHaveBeenCalled();
    expect(c.sendTracked.mock.calls[0][2].messageSender).toEqual({ session: CALLER, label: undefined, replaceKey: undefined });
    expect(c.introduce).not.toHaveBeenCalled();
  });
});

describe("a message from an agent of this computer to an agent on a remote backend says how to answer it", () => {
  const OFF = "The message doesn't say how to answer it: messages from agents on build-box are off on this computer, so " +
    "answers can't reach agent-coordinator until the person here runs dure profiles messages build-box on.";
  const LONG = `The message leaves out how to answer it, which would take it over 64 KiB: "${ANSWER}"`;
  const LISTED = { id: "agent-term", name: "worker", runtimeBinding: { source: "ssh", backendProfileId: "build-box",
    sessionId: "session-term", workspaceId: "workspace-term" } };
  function listedRemote(args, options = {}) {
    const f = headless();
    return command(args, { f, listed: [LISTED], placed: remote(f), environment: CALLER_ENV, ...options });
  }

  describe("short when dure there and this computer's backend both read the beginning of an Agent ID (#2924)", () => {
    const SENDER = { clientId: "computer-0123456789", agentId: "agent-970661a0c0ffee00c0ffee00c0ffee00" };
    const BEGINNINGS = [CLIENT_OUTBOX_CAPABILITY, CLIENT_OUTBOX_RECIPIENT_BEGINNING_CAPABILITY];
    const serving = (capabilities) => async () => ({ profile: { id: "local", expected: { capabilities } } });
    /** dure send --backend build-box worker hello from SENDER, to a remote whose profile expects `theirs`, with
     * this computer's backend serving `ours`. */
    function answered(theirs, ours) {
      const f = headless();
      return command(["--backend", "build-box", "worker", "hello"], { f, named: remote(f, theirs), client: SENDER,
        introduced: SENDER, environment: CALLER_ENV, ownBackend: serving(ours) });
    }

    it("ends the message with Answer: `dure send 970661a0 <text>`", async () => {
      const c = await answered(BEGINNINGS, BEGINNINGS);
      expect(c.failures).toEqual([]);
      expect(c.sendTracked.mock.calls[0][1]).toBe("hello\n\nAnswer: `dure send 970661a0 <text>`");
    });

    it.each([
      ["an older dure there", [CLIENT_OUTBOX_CAPABILITY], BEGINNINGS],
      ["an older backend here", BEGINNINGS, [CLIENT_OUTBOX_CAPABILITY]],
    ])("keeps the long line for %s", async (_case, theirs, ours) => {
      const c = await answered(theirs, ours);
      expect(c.failures).toEqual([]);
      expect(c.sendTracked.mock.calls[0][1]).toBe("hello\n\nTo answer it, run `dure send --to-client " +
        "agent-970661a0c0ffee00c0ffee00c0ffee00 --client computer-0123456789 <text>`.");
    });
  });

  it("asks this computer's backend whether messages from there are on, before anything is sent", async () => {
    const c = await command(["--backend", "build-box", "worker", "hello"], { environment: CALLER_ENV });
    expect(c.failures).toEqual([]);
    expect(c.messagesFrom).toHaveBeenCalledWith("build-box");
    expect(c.messagesFrom.mock.invocationCallOrder[0]).toBeLessThan(c.sendTracked.mock.invocationCallOrder[0]);
  });

  it("leaves the line out while messages from there are off, and tells the sender once that backend took the " +
    "message", async () => {
    const tracked = await command(["--backend", "build-box", "worker", "hello"], { environment: CALLER_ENV, messagesOn: false });
    expect(tracked.failures).toEqual([]);
    expect(tracked.sendTracked.mock.calls[0][1]).toBe("hello");
    expect(tracked.sendTracked.mock.calls[0][2].messageTitle).toBe(FROM_CLIENT);
    expect(tracked.warned).toBe(`${OFF}\n`);
    expect(tracked.printed).toContain("Message accepted.\n");
    // Introduced all the same, so that turning messages on with scope introduced lets its answers through.
    expect(tracked.introduce).toHaveBeenCalledWith({ profileId: "build-box", caller: { agentId: "agent-coordinator" } });

    const chat = await command(["--backend", "build-box", "chatty", "hello"], {
      environment: { ...CALLER_ENV, ...scratchHome() }, messagesOn: false });
    expect(chat.failures).toEqual([]);
    expect(chat.f.writes()[0].body.input).toBe(`${FROM_CLIENT} hello`);
    expect(chat.warned).toContain(`${OFF}\n`);
  });

  it("tells the sender nothing of a message that wasn't sent, and tells the sender of a draft", async () => {
    // One stderr spy per test: the draft's warnings come after this send's.
    const refused = new SendFailure("message_submission_refused", "The backend refused the message. Nothing was stored.");
    const c = await command(["--backend", "build-box", "worker", "hello"], { environment: CALLER_ENV, messagesOn: false,
      sendTracked: vi.fn(async () => { throw refused; }) });
    expect(c.failures).toEqual(["The backend refused the message. Nothing was stored."]);
    expect(c.warned).not.toContain("are off");

    const draft = await listedRemote(["worker", "--no-enter", "hello"], { messagesOn: false });
    expect(draft.failures).toEqual([]);
    expect(draft.send.mock.calls[0][2]).toBe(`${FROM_CLIENT} hello`);
    expect(draft.warned).toContain(`${OFF}\n`);
    expect(draft.introduce).not.toHaveBeenCalled();
  });

  it("leaves the line out of a message it would take over 64 KiB, sends the message, and quotes the line to the " +
    "sender", async () => {
    // A tracked message's body is bounded alone; it fits without the line.
    const body = "x".repeat(64 * 1024 - ANSWER.length);
    const tracked = await command(["--backend", "build-box", "worker", body], { environment: CALLER_ENV });
    expect(tracked.failures).toEqual([]);
    expect(tracked.sendTracked.mock.calls[0][1]).toBe(body);
    expect(tracked.warned).toBe(`${LONG}\n`);
    // Terminal input is bounded with its header.
    const typed = "x".repeat(64 * 1024 - FROM_CLIENT.length - 1 - ANSWER.length);
    const terminal = await listedRemote(["worker", typed]);
    expect(terminal.failures).toEqual([]);
    expect(terminal.send.mock.calls[0][2]).toBe(`${FROM_CLIENT} ${typed}`);
    expect(terminal.warned).toContain(`${LONG}\n`);
  });

  it("keeps the line in a message that reaches the bound with it", async () => {
    const body = "x".repeat(64 * 1024 - ANSWER.length - 2);
    const c = await command(["--backend", "build-box", "worker", body], { environment: CALLER_ENV });
    expect(c.failures).toEqual([]);
    expect(c.sendTracked.mock.calls[0][1]).toBe(answerable(body));
    expect(Buffer.byteLength(answerable(body))).toBe(64 * 1024);
    expect(c.warned).toBe("");
  });

  it("keeps the line when this computer's backend can't say whether messages from there are on", async () => {
    const c = await command(["--backend", "build-box", "worker", "hello"], { environment: CALLER_ENV, messagesOn: undefined });
    expect(c.failures).toEqual([]);
    expect(c.sendTracked.mock.calls[0][1]).toBe(answerable("hello"));
    expect(c.warned).toBe("");
  });

  it("says nothing of answers when the agent this computer's backend names couldn't be answered by --to-client",
    async () => {
      const c = await command(["--backend", "build-box", "worker", "hello"], { environment: CALLER_ENV,
        client: { clientId: "computer-0123456789", agentId: "agent:with:colons" } });
      expect(c.failures).toEqual([]);
      expect(c.warned).toBe("");
      expect(c.sendTracked.mock.calls[0][2].messageTitle)
        .toBe("[dure send · from agent:with:colons on client computer-0123456789]");
      expect(c.sendTracked.mock.calls[0][1]).toBe("hello");
    });
});

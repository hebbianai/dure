import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { runSendCommand } from "../cli/lib/send-command.mjs";
import { sendTrackedMessage } from "../cli/lib/tracked-message.mjs";
import { parseOpts } from "../cli/lib/cli-options.mjs";
import { BACKEND_TRANSPORT_API_VERSION, BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { parseBackendProfiles } from "../cli/lib/backend-profiles.mjs";
import { refusal, runOf, sendBackend } from "./fixtures/send-backend.mjs";

const roots = [];
afterEach(() => {
  vi.restoreAllMocks();
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

const agent = { id: "agent-1", name: "lead", project: "fixture", sessionId: "session-1",
  runtimeBinding: { runtime: "hmux_managed_v1", source: "local", hostId: "local", sessionId: "session-1", workspaceId: "workspace-1" } };

/** Collaborators for runSendCommand that record what reached each delivery path.
 * The environment is explicit so the header never depends on the test's own Session. */
function collaborators(target = agent, { environment = {}, agents } = {}) {
  const failures = [];
  return {
    parseOptions: parseOpts,
    loadRegistry: () => ({ agents: agents ?? (typeof target === "string" ? [] : [target]) }),
    resolveAgent: () => target,
    send: vi.fn(async () => ({ sessionId: "session-1", workspaceId: "workspace-1", receipt: {} })),
    sendExactSession: vi.fn(async (sessionId) => ({ sessionId, workspaceId: "workspace-1", receipt: {} })),
    targetBackend: async () => null,
    sendTracked: vi.fn(async () => ({ sessionId: "session-1", workspaceId: "workspace-1",
      receipt: { kind: "durable_message", interactionId: "message.1", receiptPath: "/private/message.1.json", deliveries: [] } })),
    sendDelivery: vi.fn(async () => null),
    fail: (message) => { failures.push(message); },
    environment,
    failures,
  };
}

function quiet() {
  vi.spyOn(process.stdout, "write").mockImplementation(() => true);
  vi.spyOn(process.stderr, "write").mockImplementation(() => true);
}

const worker = { id: "agent-2", name: "worker-3", displayName: "Review worker", project: "fixture", sessionId: "session-2",
  runtimeBinding: { runtime: "hmux_managed_v1", source: "local", hostId: "local", sessionId: "session-2", workspaceId: "workspace-1" } };
const insideWorker = { environment: { HMUX_SESSION_ID: "session-2", HMUX_WORKSPACE_ID: "workspace-1" }, agents: [agent, worker] };

describe("dure send header", () => {
  it("names a listed terminal before the backend has adopted its new Session", async () => {
    quiet();
    const c = collaborators(agent, insideWorker);
    const f = sendBackend({ capabilities: ["client_link.v1"], answers: {
      "client_link.client": refusal("client_link_agent_unknown"),
    } });
    await runSendCommand(["lead", "hello"], { ...c, callerBackend: async () => f.backend, requestBackend: f.requestBackend });
    expect(c.send.mock.calls[0][2]).toBe("[dure send · from Review worker] hello");
  });

  it("marks input sent from outside a managed Session as unregistered", async () => {
    quiet();
    const c = collaborators();
    await runSendCommand(["lead", "build", "is", "green"], c);
    expect(c.failures).toEqual([]);
    expect(c.send).toHaveBeenCalledTimes(1);
    expect(c.send.mock.calls[0][2]).toBe("[dure send · unregistered] build is green");
  });

  it("names the registered Agent whose Session runs the CLI", async () => {
    quiet();
    const c = collaborators(agent, insideWorker);
    await runSendCommand(["lead", "build is green"], c);
    expect(c.failures).toEqual([]);
    expect(c.send.mock.calls[0][2]).toBe("[dure send · from Review worker] build is green");
  });

  it("sends as unregistered from a Session no registered Agent owns", async () => {
    quiet();
    const unknown = collaborators(agent, { ...insideWorker, environment: { HMUX_SESSION_ID: "session-9" } });
    await runSendCommand(["lead", "hello"], unknown);
    expect(unknown.send.mock.calls[0][2]).toBe("[dure send · unregistered] hello");
    const ambiguous = collaborators(agent, { ...insideWorker, agents: [worker, { ...worker, id: "agent-3" }] });
    await runSendCommand(["lead", "hello"], ambiguous);
    expect(ambiguous.send.mock.calls[0][2]).toBe("[dure send · unregistered] hello");
  });

  it("puts the --from label inside the header", async () => {
    quiet();
    const c = collaborators(agent, insideWorker);
    await runSendCommand(["lead", "--from", "ci-bot", "build", "is", "green"], c);
    expect(c.send.mock.calls[0][2]).toBe("[dure send · from Review worker · label ci-bot] build is green");
    const outside = collaborators();
    await runSendCommand(["lead", "--from", "ci-bot", "hello"], outside);
    expect(outside.send.mock.calls[0][2]).toBe("[dure send · unregistered · label ci-bot] hello");
  });

  it("adds the header for an exact Session target", async () => {
    quiet();
    const c = collaborators("session-1");
    await runSendCommand(["session-1", "--from", "release bot", "hello"], c);
    expect(c.failures).toEqual([]);
    expect(c.sendExactSession.mock.calls[0][1]).toBe("[dure send · unregistered · label release bot] hello");
  });

  it("adds the header to file text and keeps the text after it exact", async () => {
    quiet();
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-send-header-"));
    roots.push(root);
    const file = path.join(root, "input.txt");
    fs.writeFileSync(file, "first\n  second\n");
    const c = collaborators();
    await runSendCommand(["lead", "--file", file, "--no-enter"], c);
    expect(c.failures).toEqual([]);
    expect(c.send.mock.calls[0][2]).toBe("[dure send · unregistered] first\n  second\n");
  });

  it("titles a durable inbox message with the header and keeps its body exact", async () => {
    quiet();
    const c = collaborators(agent, insideWorker);
    await runSendCommand(["lead", "--track", "--from", "ci-bot", "hello"], c);
    expect(c.failures).toEqual([]);
    const [, text, opts] = c.sendTracked.mock.calls[0];
    expect(text).toBe("hello");
    expect(opts.messageTitle).toBe("[dure send · from Review worker · label ci-bot]");
    expect(opts.messageSender).toEqual({ session: { sessionId: "session-2", workspaceId: "workspace-1" }, label: "ci-bot" });
    const outside = collaborators();
    await runSendCommand(["lead", "--track", "hello"], outside);
    expect(outside.sendTracked.mock.calls[0][1]).toBe("hello");
    expect(outside.sendTracked.mock.calls[0][2].messageTitle).toBe("[dure send · unregistered]");
    expect(outside.sendTracked.mock.calls[0][2].messageSender).toEqual({ session: null, label: undefined });
  });

  it.each(["/compact", "/compact\n", " /compact", "/model opus", "/project:review-pr 12",
    "/superpowers:brainstorm", "/compact keep\nthe API notes"])(
    "sends the provider command %j exactly as written", async (command) => {
      quiet();
      const c = collaborators(agent, insideWorker);
      await runSendCommand(["lead", "--", command], c);
      expect(c.failures).toEqual([]);
      expect(c.send.mock.calls[0][2]).toBe(command);
    });

  it.each(["/tmp/report.txt is ready", "/", "// not a command", "/ compact", "please /compact"])(
    "adds the header to %j, which is not one provider command", async (text) => {
      quiet();
      const c = collaborators();
      await runSendCommand(["lead", "--", text], c);
      expect(c.send.mock.calls[0][2]).toBe(`[dure send · unregistered] ${text}`);
    });

  it("refuses to label a provider command before anything is sent", async () => {
    quiet();
    const c = collaborators();
    await runSendCommand(["lead", "--from", "ci-bot", "/compact"], c);
    expect(c.failures).toEqual(["--from cannot label a provider command such as /compact; it is sent exactly as written. Nothing was sent."]);
    expect(c.send).not.toHaveBeenCalled();
  });

  it("treats --from after -- as message text", async () => {
    quiet();
    const c = collaborators();
    await runSendCommand(["lead", "--", "--from", "ci-bot"], c);
    expect(c.failures).toEqual([]);
    expect(c.send.mock.calls[0][2]).toBe("[dure send · unregistered] --from ci-bot");
  });

  it("trims the label", async () => {
    quiet();
    const c = collaborators();
    await runSendCommand(["lead", "--from", "  ci-bot  ", "hello"], c);
    expect(c.send.mock.calls[0][2]).toBe("[dure send · unregistered · label ci-bot] hello");
  });

  it.each([
    [["--from"], "--from requires a sender name"],
    [["--from", "--json"], "--from requires a sender name"],
    [["--from", "   "], "--from requires a sender name"],
    [["--from", "a", "--from", "b"], "Choose --from once"],
    [["--from", "ci\nbot"], "--from must be one line without control characters"],
    [["--from", "ci\u001b[2Jbot"], "--from must be one line without control characters"],
    [["--from", "x".repeat(65)], "--from accepts at most 64 characters"],
  ])("refuses %j before anything is sent", async (flags, message) => {
    quiet();
    const c = collaborators();
    await runSendCommand(["lead", ...flags, ...(flags.length === 1 ? [] : ["hello"])], c);
    expect(c.failures).toEqual([message]);
    expect(c.send).not.toHaveBeenCalled();
    expect(c.sendTracked).not.toHaveBeenCalled();
  });

  it("passes a --replaces key with the sender of a tracked message", async () => {
    quiet();
    const c = collaborators(agent, insideWorker);
    await runSendCommand(["lead", "--track", "--replaces", " build-status ", "Building: 60%."], c);
    expect(c.failures).toEqual([]);
    const [, text, opts] = c.sendTracked.mock.calls[0];
    expect(text).toBe("Building: 60%.");
    expect(opts.messageTitle).toBe("[dure send · from Review worker]");
    expect(opts.messageSender).toEqual({ session: { sessionId: "session-2", workspaceId: "workspace-1" }, replaceKey: "build-status" });
    const inboxRun = collaborators();
    inboxRun.sendDelivery.mockResolvedValue("inbox");
    await runSendCommand(["lead", "--replaces", "build-status", "Building: 70%."], inboxRun);
    expect(inboxRun.failures).toEqual([]);
    expect(inboxRun.sendTracked.mock.calls[0][2].messageSender.replaceKey).toBe("build-status");
  });

  it("refuses --replaces for terminal input, which has nothing to replace", async () => {
    quiet();
    const c = collaborators();
    await runSendCommand(["lead", "--replaces", "build-status", "Building: 60%."], c);
    expect(c.failures).toEqual(["--replaces applies only to a tracked message, which waits in the inbox; send with --track. Nothing was sent."]);
    expect(c.send).not.toHaveBeenCalled();
    expect(c.sendTracked).not.toHaveBeenCalled();
  });

  it.each([
    [["--replaces"], "--replaces requires a key"],
    [["--replaces", "--json"], "--replaces requires a key"],
    [["--replaces", "a", "--replaces", "b"], "Choose --replaces once"],
    [["--replaces", "build\nstatus"], "--replaces must be one line without control characters"],
    [["--replaces", "k".repeat(65)], "--replaces accepts at most 64 characters"],
  ])("refuses the key %j before anything is sent", async (flags, message) => {
    quiet();
    const c = collaborators();
    await runSendCommand(["lead", "--track", ...flags, ...(flags.length === 1 ? [] : ["hello"])], c);
    expect(c.failures).toEqual([message]);
    expect(c.sendTracked).not.toHaveBeenCalled();
  });

  it("accepts a 64-character label, counted in characters", async () => {
    quiet();
    const c = collaborators();
    const name = "봇".repeat(64);
    await runSendCommand(["lead", "--from", name, "hi"], c);
    expect(c.failures).toEqual([]);
    expect(c.send.mock.calls[0][2]).toBe(`[dure send · unregistered · label ${name}] hi`);
  });

  it("documents the header and its limits in help", async () => {
    let output = "";
    vi.spyOn(process.stdout, "write").mockImplementation((chunk) => { output += chunk; return true; });
    await runSendCommand(["--help"], collaborators());
    expect(output).toContain("--from NAME");
    expect(output).toContain("--replaces KEY");
    expect(output).toContain("[dure send · from AGENT]");
    expect(output).toContain("[dure send · unregistered]");
    expect(output).toContain("a missing header does not prove that a person typed the text");
    expect(output).toContain("must come from the person in the app");
  });
});

describe("tracked message title", () => {
  const generation = { runnerPrincipal: "owner", runnerInstance: "runner", channelEpoch: "1", hostInstanceId: "host", terminalEpoch: "epoch" };
  const live = { session: { sessionId: "session", workspaceId: "workspace", provider: { id: "codex" }, liveness: { exactGeneration: true }, runtime: { sessionClass: "managed", generation } } };
  const context = { target: { authority: { workspaceId: "workspace" } }, coordinatorGrant: { participant: "author" }, interactionCapability: "secret-capability", endpointFence: { endpointRef: "endpoint" } };

  const recordsSenders = { profile: { id: "local", expected: { capabilities: ["orchestration.interaction.sender_v1"] } } };
  const sender = { session: { sessionId: "session-2", workspaceId: "workspace-1" }, label: "ci-bot" };

  async function openedBody(options) {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-send-sender-"));
    roots.push(root);
    const request = vi.fn(async (_, method) => method.startsWith("dispatch.context") ? context : { deliveries: [] });
    await sendTrackedMessage({ sessionId: "session", workspaceId: "workspace" }, "hello", {
      environment: { DURE_HOME: root }, backend: { profile: { id: "local" } }, querySession: async () => live, request, ...options,
    });
    const [, method, body] = request.mock.calls[1];
    expect(method).toBe("interaction.message.open.exact-session");
    expect(body.descriptionMarkdown).toBe("hello");
    return body;
  }

  it("opens the message with the header as its title", async () => {
    expect((await openedBody({ title: "[dure send · unregistered · label ci-bot]" })).title).toBe("[dure send · unregistered · label ci-bot]");
  });

  it("names its Session and label to a backend that records senders", async () => {
    expect((await openedBody({ backend: recordsSenders, sender })).sender).toEqual(sender);
    expect((await openedBody({ backend: recordsSenders, sender: { session: null, label: "ci-bot" } })).sender)
      .toEqual({ label: "ci-bot" });
    expect(await openedBody({ backend: recordsSenders, sender: { session: null } })).not.toHaveProperty("sender");
  });

  it("names no sender to an older backend, which would refuse the field", async () => {
    expect(await openedBody({ sender })).not.toHaveProperty("sender");
  });

  it("names a replace key to a backend that records them", async () => {
    const recordsKeys = { profile: { id: "local", expected: { capabilities: ["orchestration.interaction.sender_v1", "orchestration.interaction.replace_key_v1"] } } };
    expect((await openedBody({ backend: recordsKeys, sender: { ...sender, replaceKey: "build-status" } })).sender)
      .toEqual({ ...sender, replaceKey: "build-status" });
  });

  it("refuses a replace key before anything is sent when the backend cannot record it", async () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-send-sender-"));
    roots.push(root);
    const request = vi.fn();
    const querySession = vi.fn(async () => live);
    await expect(sendTrackedMessage({ sessionId: "session", workspaceId: "workspace" }, "hello", {
      environment: { DURE_HOME: root }, backend: recordsSenders, querySession, request,
      sender: { ...sender, replaceKey: "build-status" },
    })).rejects.toMatchObject({ code: "dure_send_replace_key_unsupported", message: expect.stringContaining("Nothing was sent.") });
    expect(querySession).not.toHaveBeenCalled();
    expect(request).not.toHaveBeenCalled();
    expect(fs.readdirSync(root)).toEqual([]);
  });
});

describe("dure send header from an Agent the app's list does not name", () => {
  /** A backend without the app: worker (agent-term) runs in Session
   * session-term, chatty (agent-chat) in Chat; each was started by a Run. */
  const headless = ({ owners = { "session-term": ["agent-term"] }, answers, registry = [] } = {}) => {
    const f = sendBackend({
      agents: { "agent-term": { interactionProfile: "native_cli", sessionId: "session-term", workspaceId: "workspace-term" } },
      runs: [runOf({ agentId: "agent-term", name: "worker", workspaceId: "workspace-term" }),
        runOf({ agentId: "agent-chat", name: "chatty" })],
      owners, answers,
    });
    return { f, registry };
  };
  const chatToolShell = { DURE_AGENT_ID: "agent-chat", HMUX_SESSION_ID: "claude-chat-relay", HMUX_WORKSPACE_ID: "workspace-chat" };
  const workerTerminal = { HMUX_SESSION_ID: "session-term", HMUX_WORKSPACE_ID: "workspace-term" };

  async function command(args, environment, { f, registry } = headless()) {
    quiet();
    const failures = [];
    const c = {
      parseOptions: parseOpts, loadRegistry: () => ({ agents: registry }), resolveAgent: (_registry, query) => query,
      sendDelivery: vi.fn(async () => null), fail: (message) => failures.push(message), environment,
      sendExactSession: vi.fn(async (sessionId, _text, opts) => ({ sessionId, workspaceId: opts.workspace, receipt: {} })),
      sendTracked: vi.fn(), targetBackend: async () => f.backend, callerBackend: async () => f.backend, requestBackend: f.requestBackend,
    };
    await runSendCommand(args, c);
    expect(failures).toEqual([]);
    return { ...c, f };
  }
  const sentText = (c) => c.sendExactSession.mock.calls[0]?.[1] ?? c.f.writes()[0]?.body.input;

  it("names a Chat agent's tool shell by the Run that started its Agent", async () => {
    const c = await command(["worker", "hello"], chatToolShell);
    expect(sentText(c)).toBe("[dure send · from chatty] hello");
  });

  it("names a terminal Agent by the Run of the one Agent its backend binds to the Session", async () => {
    const c = await command(["chatty", "--from", "ci", "hello"], workerTerminal);
    expect(sentText(c)).toBe("[dure send · from worker · label ci] hello");
  });

  it("names the sender as the app's list shows it, when the list has it", async () => {
    const listed = { id: "agent-chat", name: "chatty", displayName: "Chat helper", project: "qa", sessionId: "claude-chat-relay" };
    const c = await command(["worker", "hello"], chatToolShell, headless({ registry: [listed] }));
    expect(sentText(c)).toBe("[dure send · from Chat helper] hello");
    expect(c.f.requests.filter((request) => request.body.selector === "agent-chat")).toEqual([]);
  });

  it.each([
    ["the Session is bound to two Agents", workerTerminal, { owners: { "session-term": ["agent-term", "agent-chat"] } }],
    ["the Agent has no Run record", { ...chatToolShell, DURE_AGENT_ID: "agent-app" }, {}],
    ["the backend does not answer", chatToolShell, { answers: { "agent_spawn.list": (request) =>
      request.body.selector === "agent-chat" ? new BackendTransportError("backend_transport_timeout")
        : { schemaVersion: 1, nextCursor: null, runs: [runOf({ agentId: "agent-term", name: "worker",
          workspaceId: "workspace-term" })] } } }],
  ])("stays unregistered, and still sends, when %s", async (_case, environment, backend) => {
    const c = await command(["worker", "hello"], environment, headless(backend));
    expect(sentText(c)).toBe("[dure send · unregistered] hello");
  });

  it.each([["a Chat agent's tool shell", chatToolShell, ["worker", "hello"], "chatty"],
    ["a terminal", workerTerminal, ["chatty", "hello"], "worker"]])(
    "names the sender in %s by its Run where the app lists only other Agents", async (_case, environment, args, name) => {
      const listed = { id: "agent-other", name: "other", project: "qa", sessionId: "session-other" };
      const c = await command(args, environment, headless({ registry: [listed] }));
      expect(sentText(c)).toBe(`[dure send · from ${name}] hello`);
    });

  it("stays unregistered when nothing knows the Agent the environment names, though the app lists one in its Session", async () => {
    const listed = { id: "agent-term", name: "worker", displayName: "Review worker", project: "qa", sessionId: "session-term" };
    const c = await command(["chatty", "hello"], { ...workerTerminal, DURE_AGENT_ID: "agent-elsewhere" },
      headless({ registry: [listed] }));
    expect(sentText(c)).toBe("[dure send · unregistered] hello");
  });

  it("asks nothing about the sender of a provider command, which goes without a header", async () => {
    const c = await command(["chatty", "/compact"], chatToolShell);
    expect(sentText(c)).toBe("/compact");
    expect(c.f.requests.filter((request) => request.body.selector === "agent-chat")).toEqual([]);
  });

  it("gives the first read 2.5 s when local backend discovery takes no time", async () => {
    quiet();
    vi.spyOn(Date, "now").mockReturnValue(Date.now());
    const profile = parseBackendProfiles(JSON.stringify({ schemaVersion: 1, kind: "dure.backend_profiles", profiles: [{
      id: "local", default: true, transport: { kind: "local", endpoint: { kind: "unix_socket", path: "/fixture/backend.sock" } },
      auth: { kind: "peer" }, trust: { kind: "local_peer" },
      expected: { backendId: "local-backend", generation: "generation-1",
        protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } }, capabilities: ["agent_spawn.list"] },
      deadlineMs: 185_000,
    }] })).profiles[0];
    const reads = [];
    const localExchange = async (_endpoint, bytes, { deadlineMs }) => {
      const request = JSON.parse(Buffer.from(bytes).toString("utf8"));
      reads.push([request.operation, deadlineMs]);
      return { kind: "success", stdout: Buffer.from(`${JSON.stringify({ schemaVersion: 1,
        apiVersion: BACKEND_TRANSPORT_API_VERSION, kind: "dure.backend.response", requestId: request.requestId,
        backend: { id: "local-backend", generation: "generation-1", protocol: { major: 1, minor: 0 },
          capabilities: profile.expected.capabilities, observedAtMs: Date.now() },
        result: { schemaVersion: 1, nextCursor: null, runs: [runOf({ agentId: "agent-chat", name: "chatty" })] } })}\n`) };
    };
    const sendExactSession = vi.fn(async (sessionId) => ({ sessionId, workspaceId: "workspace-1", receipt: {} }));
    const failures = [];
    // No requestBackend, as the CLI entry runs it; the target is an exact Session no backend is asked about.
    await runSendCommand(["session-plain", "hello"], {
      parseOptions: parseOpts, loadRegistry: () => ({ agents: [] }), resolveAgent: (_registry, query) => query,
      sendDelivery: async () => null, fail: (message) => failures.push(message), environment: chatToolShell,
      sendExactSession, sendTracked: vi.fn(),
      targetBackend: async () => null, callerBackend: async () => ({ profile, transportOptions: { localExchange } }),
    });
    expect(failures).toEqual([]);
    expect(sendExactSession.mock.calls[0][1]).toBe("[dure send · from chatty] hello");
    expect(reads).toEqual([["agent_spawn.list", 2500]]);
  });

  it("asks the backend nothing about a sender outside an Agent", async () => {
    const c = await command(["worker", "hello"], {});
    expect(sentText(c)).toBe("[dure send · unregistered] hello");
    expect(c.f.operations()).not.toContain("agent_runtime.native_session.resolve.v1");
    expect(c.f.requests.filter((request) => request.operation === "agent_spawn.list")).toHaveLength(1);
  });
});


describe("send message option placement", () => {
  it("rejects an unknown flag before looking up the recipient", async () => {
    const c = { ...collaborators(), loadRegistry: vi.fn(), resolveAgent: vi.fn(), fail: vi.fn() };
    await runSendCommand(["--trak", "worker", "hi"], c);
    expect(c.fail).toHaveBeenCalledWith(expect.stringContaining("Unknown flag --trak. Did you mean --track?"), 2);
    expect(c.loadRegistry).not.toHaveBeenCalled();
    expect(c.resolveAgent).not.toHaveBeenCalled();
    expect(c.send).not.toHaveBeenCalled();
  });

  it.each(["--help", "-h", "--client", "--to-client", "--via"])(
    "refuses %s if the send parser leaves it in the message", async (flag) => {
      quiet();
      const c = collaborators();
      await runSendCommand(["lead", "hello", flag], c);
      expect(c.failures).toEqual([`${flag} came after the message; put options before the message or before --`]);
      expect(c.send).not.toHaveBeenCalled();
      expect(c.sendTracked).not.toHaveBeenCalled();
    });

  it.each(["--json", "--file", "--stdin", "--track", "--from", "--replaces", "--no-enter", "--help", "-h"])(
    "refuses trailing %s before any delivery", async (flag) => {
      quiet();
      for (const message of [["--", "hello"], ["hello", "--"]]) {
        const c = collaborators();
        c.fail = vi.fn();
        await runSendCommand(["lead", ...message, flag], c);
        expect(c.fail).toHaveBeenCalledWith(`${flag} came after the message; put options before the message or before --`, 2);
        expect(c.send).not.toHaveBeenCalled();
        expect(c.sendExactSession).not.toHaveBeenCalled();
        expect(c.sendTracked).not.toHaveBeenCalled();
      }
    });

  it.each([
    [["--json", "use --json here"], "use --json here"],
    [["use --json here", "--json"], "use --json here"],
    [["hello", "--no-enter"], "hello"],
    [["--json", "--", "-dash", "--unknown"], "-dash --unknown"],
  ])("keeps quoted and dash text with parsed options: %j", async (args, text) => {
    quiet();
    const c = collaborators();
    await runSendCommand(["lead", ...args], c);
    expect(c.failures).toEqual([]);
    expect(c.send.mock.calls[0][2]).toBe(`[dure send · unregistered] ${text}`);
  });
});

describe("inbox wake selection", () => {
  it.each(["quiet", "urgent"])("routes --%s through tracked delivery", async (urgency) => {
    quiet();
    const c = collaborators();
    await runSendCommand(["lead", "--" + urgency, "report"], c);
    expect(c.failures).toEqual([]);
    expect(c.send).not.toHaveBeenCalled();
    expect(c.sendTracked.mock.calls[0][2].wakeUrgency).toBe(urgency);
  });

  it("refuses conflicting wake flags before sending", async () => {
    quiet();
    const c = collaborators();
    await runSendCommand(["lead", "--urgent", "--quiet", "report"], c);
    expect(c.failures.join(" ")).toContain("--urgent and --quiet");
    expect(c.sendTracked).not.toHaveBeenCalled();
    expect(c.send).not.toHaveBeenCalled();
  });
});

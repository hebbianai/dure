import { afterEach, describe, expect, it, vi } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { remoteRefusalDetails } from "../cli/lib/backend-transport-error.mjs";
import { CLIENT_OUTBOX_CAPABILITY, extractToClient, messageStatus, parseWaitForRoom, sendToClient, toClientRoutes } from "../cli/lib/client-outbox-send.mjs";
import { parseOpts } from "../cli/lib/cli-options.mjs";
import { runSendCommand } from "../cli/lib/send-command.mjs";

afterEach(() => vi.restoreAllMocks());

const backend = (capabilities = [CLIENT_OUTBOX_CAPABILITY]) => ({
  profile: { id: "local", expected: { capabilities } },
  transportOptions: {},
});
const insideChatAgent = { DURE_AGENT_ID: "agent-work" };
const insideTerminalAgent = { HMUX_SESSION_ID: "session-1", HMUX_WORKSPACE_ID: "workspace-1" };
const receipt = { schemaVersion: 1, entryId: "0".repeat(32), clientId: "computer-0123456789", state: "queued" };
const hostBackend = { profile: { id: "local" } };

function remote(code) {
  return new BackendTransportError("backend_transport_remote_error", { details: { code } });
}

describe("dure send --to-client flags", () => {
  it("reads the agent and computer before the shared parser and leaves the rest", () => {
    expect(extractToClient(["--to-client", "claude-1", "--client", "computer-0123456789", "hi", "--", "--to-client"]))
      .toEqual({ toClient: { agent: "claude-1" }, clientId: "computer-0123456789", remaining: ["hi", "--", "--to-client"] });
    expect(extractToClient(["--to-client", "--parent", "done", "--", "--parent"]))
      .toEqual({ toClient: { parent: true }, clientId: undefined, remaining: ["done", "--", "--parent"] });
    // An ordinary send keeps every word, flags its text names included.
    for (const args of [["lead", "hi"], ["lead", "pass", "--client", "x"], ["lead", "use", "--to-client", "claude-1"]]) {
      expect(extractToClient(args)).toEqual({ toClient: undefined, clientId: undefined, remaining: args });
    }
    expect(() => extractToClient(["--to-client"])).toThrow(/requires an agent/);
    expect(() => extractToClient(["--to-client", "--client", "x", "hi"])).toThrow(/requires an agent name or Agent ID, --parent, or --via/);
    // --via names a backend profile and an Agent ID there, before the text.
    expect(extractToClient(["--to-client", "--via", "gpu-box", "claude-7", "--client", "computer-0123456789", "ping"]))
      .toEqual({ toClient: { relay: { profileId: "gpu-box", agentId: "claude-7" } }, clientId: "computer-0123456789", remaining: ["ping"] });
    for (const args of [["--to-client", "--via"], ["--to-client", "--via", "gpu-box"], ["--to-client", "--via", "gpu-box", "--client"]]) {
      expect(() => extractToClient(args)).toThrow(/--via requires the computer's profile ID/);
    }
    // Anywhere but first, --via would be read as the message's words.
    for (const args of [["--to-client", "claude-7", "--via", "gpu-box", "hi"], ["--to-client", "--parent", "--via", "gpu-box", "claude-7", "hi"]]) {
      expect(() => extractToClient(args)).toThrow(/--via goes right after --to-client/);
    }
    expect(extractToClient(["--to-client", "claude-7", "say", "--", "--via"]).remaining).toEqual(["say", "--", "--via"]);
    // --parent names the recipient: anywhere else it would eat a word of the message.
    expect(() => extractToClient(["--to-client", "claude-1", "--parent", "PR", "opened"])).toThrow(/goes right after --to-client/);
    expect(() => extractToClient(["--to-client", "--parent", "--client", "computer-0123456789", "hi"]))
      .toThrow(/takes no --client/);
    expect(extractToClient(["--to-client", "claude-1", "say", "--", "--parent"]).remaining).toEqual(["say", "--", "--parent"]);
    expect(() => extractToClient(["--to-client", "claude-1", "--client"])).toThrow(/requires a computer ID/);
    expect(extractToClient(["--to-client", "claude-1", "--wait-for-room", "30m", "hi"]))
      .toEqual({ toClient: { agent: "claude-1" }, clientId: undefined, waitForRoom: { ms: 30 * 60_000, label: "30m" }, remaining: ["hi"] });
    expect(extractToClient(["--to-client", "--parent", "--wait-for-room", "2h", "done"]))
      .toEqual({ toClient: { parent: true }, clientId: undefined, waitForRoom: { ms: 2 * 3_600_000, label: "2h" }, remaining: ["done"] });
    expect(extractToClient(["--to-client", "claude-1", "say", "--", "--wait-for-room", "30m"]).remaining)
      .toEqual(["say", "--", "--wait-for-room", "30m"]);
    expect(() => extractToClient(["--to-client", "claude-1", "--wait-for-room"])).toThrow(/requires a duration/);
    expect(() => extractToClient(["--to-client", "claude-1", "--wait-for-room", "30m", "--wait-for-room", "10m", "hi"]))
      .toThrow(/Choose --wait-for-room once/);
    for (const bad of ["0s", "0m", "3h", "121m", "7201s", "1d", "-5m", "30", "soon"]) {
      expect(() => parseWaitForRoom(bad), bad).toThrow(/up to 2h/);
    }
    expect(parseWaitForRoom("30s")).toEqual({ ms: 30_000, label: "30s" });
    expect(parseWaitForRoom("120m")).toEqual({ ms: 2 * 3_600_000, label: "120m" });
  });
});

describe("sendToClient", () => {
  it.each([[{ agent: "claude-1" }, "claude-1"], [{ parent: true }, "The agent that started this one"],
    [{ relay: { profileId: "gpu-box", agentId: "claude-7" } }, "claude-7"]])(
    "leaves no provider command for %j, whose inbox would hand it over as a message", async (to, name) => {
      const request = vi.fn();
      await expect(sendToClient({ to, text: "/compact", backend: backend(), environment: insideChatAgent, request }))
        .rejects.toMatchObject({ code: "dure_send_target_unavailable", deliveryState: "not_sent",
          message: `${name} would read /compact as a message in its inbox, not run it: a provider command runs only in an ` +
            "agent's terminal or Chat. Nothing was sent." });
      expect(request).not.toHaveBeenCalled();
    });

  it("leaves the message with the agent this process runs as", async () => {
    const request = vi.fn(async () => ({ result: receipt }));
    await expect(sendToClient({ to: { agent: "claude-1" }, text: "the build is green", backend: backend(),
      environment: insideChatAgent, request })).resolves.toEqual(receipt);
    expect(request).toHaveBeenCalledWith({ id: "local", expected: { capabilities: [CLIENT_OUTBOX_CAPABILITY] } }, {
      operation: "client_outbox.send",
      body: {
        schemaVersion: 1,
        recipient: { name: "claude-1" },
        content: { kind: "message", text: "the build is green" },
        sender: { agentId: "agent-work" },
      },
      requiredCapabilities: [CLIENT_OUTBOX_CAPABILITY],
    }, {});
    await sendToClient({ to: { agent: "claude-1" }, text: "hi", clientId: "computer-0123456789", backend: backend(),
      environment: insideTerminalAgent, request });
    expect(request.mock.calls[1][1].body).toMatchObject({
      clientId: "computer-0123456789",
      sender: { session: { sessionId: "session-1", workspaceId: "workspace-1" } },
    });
    // To the agent of a computer that started this one: the backend finds it.
    await sendToClient({ to: { parent: true }, text: "done", backend: backend(), environment: insideChatAgent, request });
    expect(request.mock.calls[2][1].body).toEqual({
      schemaVersion: 1,
      parent: true,
      content: { kind: "message", text: "done" },
      sender: { agentId: "agent-work" },
    });
  });

  it("leaves a message for the computer to relay to an agent on another backend, by its Agent ID", async () => {
    const request = vi.fn(async () => ({ result: receipt }));
    await sendToClient({ to: { relay: { profileId: "gpu-box", agentId: "claude-7" } }, text: "ping", backend: backend(),
      environment: insideChatAgent, request });
    expect(request.mock.calls[0][1].body).toEqual({
      schemaVersion: 1,
      recipient: { relay: { profileId: "gpu-box", agentId: "claude-7" } },
      content: { kind: "message", text: "ping" },
      sender: { agentId: "agent-work" },
    });
    // An Agent ID as every backend checks it: a ':' is one, a '/' isn't.
    await sendToClient({ to: { relay: { profileId: "gpu-box", agentId: "agent:7f3a" } }, text: "ping", backend: backend(),
      environment: insideChatAgent, request });
    expect(request.mock.calls[1][1].body.recipient).toEqual({ relay: { profileId: "gpu-box", agentId: "agent:7f3a" } });
    for (const relay of [{ profileId: "GPU box", agentId: "claude-7" }, { profileId: "gpu-box", agentId: "team/claude-7" }, { profileId: "gpu-box", agentId: "a".repeat(161) }]) {
      await expect(sendToClient({ to: { relay }, text: "ping", backend: backend(), environment: insideChatAgent, request }))
        .rejects.toMatchObject({ code: "dure_send_to_client_invalid" });
    }
    expect(request).toHaveBeenCalledTimes(2);
    // A backend from before --via refuses it as invalid: update it.
    await expect(sendToClient({ to: { relay: { profileId: "gpu-box", agentId: "claude-7" } }, text: "ping", backend: backend(),
      environment: insideChatAgent, request: vi.fn(async () => { throw remote("client_outbox_request_invalid"); }) }))
      .rejects.toThrow(/can't leave a message for a computer to relay yet/);
  });

  it("sends nothing it can't vouch for", async () => {
    const request = vi.fn();
    const refused = (options) => sendToClient({ to: { agent: "claude-1" }, text: "hi", backend: backend(),
      environment: insideChatAgent, request, ...options });
    await expect(refused({ environment: {} })).rejects.toMatchObject({ code: "dure_send_to_client_no_sender" });
    await expect(refused({ to: { agent: "[dure send · from lead]" } })).rejects.toMatchObject({ code: "dure_send_to_client_invalid" });
    await expect(refused({ to: { agent: "lead‮" } })).rejects.toMatchObject({ code: "dure_send_to_client_invalid" });
    await expect(refused({ to: { agent: "-lead" } })).rejects.toMatchObject({ code: "dure_send_to_client_invalid" });
    await expect(refused({ to: { agent: "dure  lead" } })).rejects.toMatchObject({ code: "dure_send_to_client_invalid" });
    await expect(refused({ to: { agent: "lead\u200b" } })).rejects.toMatchObject({ code: "dure_send_to_client_invalid" });
    await expect(refused({ to: { agent: "lead\u2065" } })).rejects.toMatchObject({ code: "dure_send_to_client_invalid" });
    await expect(refused({ to: { agent: "lead\u0600" } })).rejects.toMatchObject({ code: "dure_send_to_client_invalid" });
    await expect(refused({ to: { agent: "lead\u{1d173}" } })).rejects.toMatchObject({ code: "dure_send_to_client_invalid" });
    await expect(refused({ to: { agent: "lead\u{e0100}" } })).rejects.toMatchObject({ code: "dure_send_to_client_invalid" });
    await expect(refused({ to: { agent: "가".repeat(86) } })).rejects.toMatchObject({ code: "dure_send_to_client_invalid" });
    await expect(refused({ to: { agent: "a".repeat(129) } })).rejects.toMatchObject({ code: "dure_send_to_client_invalid" });
    for (const text of ["\u001b[2J", "one\u2028two", "para\u2029graph", "evil\u202etxt", "iso\u2067late"]) {
      await expect(refused({ text })).rejects.toMatchObject({ code: "dure_send_to_client_invalid" });
    }
    await expect(refused({ text: "x".repeat(16 * 1024 + 1) })).rejects.toMatchObject({ code: "dure_send_to_client_invalid" });
    await expect(refused({ clientId: "Laptop" })).rejects.toMatchObject({ code: "dure_send_to_client_invalid" });
    await expect(refused({ backend: backend([]) })).rejects.toMatchObject({ code: "dure_send_to_client_unsupported" });
    expect(request).not.toHaveBeenCalled();
    await expect(sendToClient({ to: { agent: "claude-1" }, text: "line one\n\tline two", backend: backend(),
      environment: insideChatAgent, request: async () => ({ result: receipt }) })).resolves.toEqual(receipt);
  });

  it("accepts plain-word and Unicode recipient names, and explains when an older host backend refuses them", async () => {
    const request = vi.fn(async () => ({ result: receipt }));
    for (const name of ["dure lead", "Dure/dure lead", "Release (2)", "서버 메시지", "가".repeat(85), "a".repeat(65)]) {
      await expect(sendToClient({ to: { agent: name }, text: "hi", backend: backend(),
        environment: insideChatAgent, request })).resolves.toEqual(receipt);
      expect(request.mock.calls.at(-1)[1].body.recipient).toEqual({ name });
    }
    // An older host backend rejects multi-word, non-ASCII, or >64-byte names as request_invalid.
    for (const name of ["dure lead", "a".repeat(65)]) {
      await expect(sendToClient({ to: { agent: name }, text: "hi", backend: backend(),
        environment: insideChatAgent, request: vi.fn(async () => { throw remote("client_outbox_request_invalid"); }) }))
        .rejects.toMatchObject({ code: "dure_send_to_client_unsupported",
          message: expect.stringMatching(/Update Dure on this host, or use the agent's Agent ID/) });
    }
    // An older linked computer backend (e.g. v0.3.157) causes the server to refuse with client_outbox_recipient_unsupported.
    for (const name of ["dure lead", "서버 메시지", "alpha/worker", "alpha/dure lead"]) {
      await expect(sendToClient({ to: { agent: name }, text: "hi", backend: backend(),
        environment: insideChatAgent, request: vi.fn(async () => { throw remote("client_outbox_recipient_unsupported"); }) }))
        .rejects.toMatchObject({
          code: "client_outbox_recipient_unsupported",
          deliveryState: "not_sent",
          message: "That computer's Dure backend doesn't support plain-word or project/name recipients yet. " +
            "Update Dure on that computer, or use the agent's Agent ID or single-word name. Nothing was sent.",
        });
    }
    await expect(sendToClient({ to: { relay: { profileId: "gpu-box", agentId: "claude-7" } }, text: "hi", backend: backend(),
      environment: insideChatAgent, request: vi.fn(async () => { throw remote("client_outbox_recipient_unsupported"); }) }))
      .rejects.toMatchObject({
        code: "client_outbox_recipient_unsupported",
        deliveryState: "not_sent",
        message: "That computer's Dure backend doesn't support relaying messages to another backend yet. " +
          "Update Dure on that computer. Nothing was sent.",
      });
    // toClientRoutes falls back to <agent-id> when the target is not a valid recipient name.
    expect(toClientRoutes("dure  lead", { backend: backend(), environment: insideChatAgent }))
      .toContain("use dure send --to-client <agent-id> instead.");
  });

  it("says what the backend refused, and lists the computers to choose from", async () => {
    const refusedWith = (code, clients = []) => vi.fn(async (_profile, { operation }) => {
      if (operation === "client_outbox.clients") return { result: { schemaVersion: 1, clients } };
      throw remote(code);
    });
    const send = (request) => sendToClient({ to: { agent: "claude-1" }, text: "hi", backend: backend(),
      environment: insideChatAgent, request });
    await expect(send(refusedWith("client_outbox_no_linked_client"))).rejects.toThrow(/No computer reads messages from this backend yet/);
    // Each by its short ID (#2924).
    await expect(send(refusedWith("client_outbox_client_ambiguous", [
      { clientId: "4cce086b".repeat(4), label: "work laptop", lastSeenAtMs: 1 },
      { clientId: "711e9f4d".repeat(4), label: "desk", lastSeenAtMs: 2 },
    ]))).rejects.toThrow("4cce086b (\"work laptop\"), 711e9f4d (\"desk\"). Name one with --client ID");
    await expect(send(refusedWith("client_outbox_full"))).rejects.toMatchObject({ code: "client_outbox_full" });
    // An older backend doesn't say which limit it was, and still names --wait-for-room.
    await expect(send(refusedWith("client_outbox_full"))).rejects.toThrow(/for that agent, for that computer, or from this agent.*--wait-for-room 30m/);
    const now = Date.now();
    const clock = vi.spyOn(Date, "now").mockReturnValue(now);
    for (const [limit, whose] of [["recipient", "already wait for that agent"], ["computer", "already wait for that computer"],
      ["sender", "from this agent already wait, whoever they are for"]]) {
      // As the transport reads the backend's answer.
      const details = remoteRefusalDetails({}, { code: "client_outbox_full", message: "full", details: { outboxFull: {
        limit, count: 64, oldestCreatedAtMs: now - 32 * 60_000, computerLastReadAtMs: now - 5_000 } } });
      const request = vi.fn(async () => { throw new BackendTransportError("backend_transport_remote_error", { details }); });
      await expect(send(request), limit).rejects.toMatchObject({ code: "client_outbox_full",
        message: `64 ${limit === "computer" ? "messages and results" : "messages"} ${whose}, as many as may. The oldest has waited 32m. That computer last read this backend ` +
          "5s ago. Send this one again once some have gone, or wait with --to-client --wait-for-room 30m. Nothing was sent." });
    }
    clock.mockRestore();
    expect(remoteRefusalDetails({}, { code: "client_outbox_full", message: "full",
      details: { outboxFull: { limit: "\u001b[2J", count: 1, oldestCreatedAtMs: 1 } } })).toEqual({ code: "client_outbox_full" });
    // Without --client, the computer was the one whose agent started this one.
    await expect(send(refusedWith("client_outbox_client_unknown"))).rejects.toThrow(/whose agent started this one doesn't read messages/);
    await expect(sendToClient({ to: { agent: "claude-1" }, text: "hi", clientId: "computer-0123456789", backend: backend(),
      environment: insideChatAgent, request: refusedWith("client_outbox_client_unknown") })).rejects.toThrow(/No computer with that ID/);
    await expect(sendToClient({ to: { parent: true }, text: "hi", backend: backend(), environment: insideChatAgent,
      request: refusedWith("client_outbox_no_parent_client") })).rejects.toMatchObject({ code: "client_outbox_no_parent_client" });
    // A backend from before --parent refuses it as invalid: update it.
    await expect(sendToClient({ to: { parent: true }, text: "hi", backend: backend(), environment: insideChatAgent,
      request: refusedWith("client_outbox_request_invalid") })).rejects.toMatchObject({ code: "dure_send_to_client_unsupported" });
    await expect(send(refusedWith("client_outbox_request_invalid"))).rejects.toBeInstanceOf(BackendTransportError);
    await expect(send(refusedWith("client_outbox_sender_unknown"))).rejects.toMatchObject({ code: "client_outbox_sender_unknown" });
  });
});

describe("--client by the beginning of a computer's ID (#2924)", () => {
  const [desk, laptop, tower] = ["4cce086b", "4cce08ff", "711e9f4d"].map((seed) => seed.repeat(4));
  const clients = [{ clientId: desk, label: "desk" }, { clientId: laptop, label: "laptop" }, { clientId: tower, label: "tower" }];
  // As the backend answers: an ID shorter than a computer ID is invalid, and one no computer has is unknown.
  const request = vi.fn(async (_profile, { operation, body }) => {
    if (operation === "client_outbox.clients") return { result: { schemaVersion: 1, clients } };
    if (body.clientId.length < 16) throw remote("client_outbox_request_invalid");
    if (!clients.some(({ clientId }) => clientId === body.clientId)) throw remote("client_outbox_client_unknown");
    return { result: { ...receipt, clientId: body.clientId } };
  });
  const send = (clientId) => sendToClient({ to: { agent: "claude-1" }, text: "hi", clientId, backend: backend(),
    environment: insideChatAgent, request });
  const asked = () => request.mock.calls.map(([, { operation, body }]) =>
    (operation === "client_outbox.send" ? body.clientId : operation));

  it("leaves the message for the one computer whose ID begins so, by its whole ID", async () => {
    request.mockClear();
    await expect(send("711e9f")).resolves.toMatchObject({ clientId: tower });
    expect(asked()).toEqual(["client_outbox.clients", tower]);
    // A whole ID goes as typed, and the computers aren't read.
    request.mockClear();
    await expect(send(desk)).resolves.toMatchObject({ clientId: desk });
    expect(asked()).toEqual([desk]);
    // A beginning as long as a whole ID may be, once the backend knows no computer with that ID.
    request.mockClear();
    await expect(send(tower.slice(0, 20))).resolves.toMatchObject({ clientId: tower });
    expect(asked()).toEqual([tower.slice(0, 20), "client_outbox.clients", tower]);
  });

  it("refuses a beginning that fits several or none, naming each that fits by its short ID, and leaves nothing", async () => {
    request.mockClear();
    await expect(send("4cce08")).rejects.toMatchObject({
      code: "client_outbox_client_ambiguous",
      message: "2 computers that take messages from this backend have IDs that begin with 4cce08: 4cce086b (\"desk\"), " +
        "4cce08ff (\"laptop\"). Name one with --client ID. Nothing was sent.",
    });
    await expect(send("abcdef12")).rejects.toMatchObject({ code: "client_outbox_client_unknown",
      message: "No computer with that ID takes messages from this backend. Nothing was sent." });
    await expect(send("abcdef12".repeat(3))).rejects.toMatchObject({ code: "client_outbox_client_unknown" });
    expect(asked()).toEqual(["client_outbox.clients", "client_outbox.clients", "abcdef12".repeat(3), "client_outbox.clients"]);
    // Fewer than 6 characters is no beginning.
    await expect(send("4cce0")).rejects.toMatchObject({ code: "dure_send_to_client_invalid" });
  });
});

describe("dure send --to-client", () => {
  function collaborators() {
    const failures = [];
    return {
      parseOptions: parseOpts,
      loadRegistry: vi.fn(),
      resolveAgent: vi.fn(),
      send: vi.fn(),
      sendExactSession: vi.fn(),
      sendTracked: vi.fn(),
      sendDelivery: vi.fn(),
      targetBackend: vi.fn(async () => hostBackend),
      sendToClient: vi.fn(async () => receipt),
      fail: (message) => { failures.push(message); },
      failures,
    };
  }

  it("leaves the text for the computer and never resolves a local agent", async () => {
    const output = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    const c = collaborators();
    await runSendCommand(["--to-client", "claude-1", "--json", "the", "build", "is", "green"], c);
    expect(c.failures).toEqual([]);
    // The outbox is this host's own backend's: the one a target with no
    // runtime binding is on, whichever profile is selected.
    expect(c.targetBackend).toHaveBeenCalledWith();
    expect(c.sendToClient).toHaveBeenCalledWith({ to: { agent: "claude-1" }, text: "the build is green", clientId: undefined,
      backend: hostBackend });
    expect(c.loadRegistry).not.toHaveBeenCalled();
    expect(c.send).not.toHaveBeenCalled();
    expect(JSON.parse(output.mock.calls[0][0])).toEqual({
      schemaVersion: 1, kind: "dure.send.to_client", agent: "claude-1", receipt,
      timeline: { stage: "queued", queuedAtMs: null, deliveredAtMs: null,
        wake: { state: "unavailable", atMs: null, reasonCode: "remote_outbox_boundary" },
        wokeAtMs: null, readAtMs: null, acknowledgedAtMs: null },
    });
    // Plain-word multi-word recipient names pass through runSendCommand unchanged.
    const multi = collaborators();
    await runSendCommand(["--to-client", "dure lead", "status", "check"], multi);
    expect(multi.failures).toEqual([]);
    expect(multi.sendToClient).toHaveBeenCalledWith({ to: { agent: "dure lead" }, text: "status check", clientId: undefined,
      backend: hostBackend });
  });

  it("reports a failed --parent send as JSON when --json follows it", async () => {
    const output = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    // The CLI's own parser, which takes a value after `--parent` for dure run.
    const c = collaborators();
    c.sendToClient = vi.fn(async () => {
      throw Object.assign(new Error("no parent"), { code: "client_outbox_no_parent_client" });
    });
    await runSendCommand(["--to-client", "--parent", "--json", "done"], c);
    const report = JSON.parse(output.mock.calls[0][0]);
    expect(report).toMatchObject({ apiVersion: "dure.send/v1", ok: false });
  });

  it("leaves it for the computer to relay with --via, and says one that doesn't relay settles it unsupported", async () => {
    const output = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    // The CLI's own parser: --via and its two words never reach it.
    const c = collaborators();
    await runSendCommand(["--to-client", "--via", "gpu-box", "claude-7", "tests", "pass"], c);
    expect(c.failures).toEqual([]);
    expect(c.sendToClient).toHaveBeenCalledWith({ to: { relay: { profileId: "gpu-box", agentId: "claude-7" } },
      text: "tests pass", clientId: undefined, backend: hostBackend });
    expect(output.mock.calls[0][0]).toBe(
      `Left for claude-7 on gpu-box, through computer ${receipt.clientId}: entry 00000000, queued. ` +
      "That computer passes it on only if it relays messages from this backend to that one; for one that doesn't, " +
      `this backend settles it unsupported.\n`);
  });

  it("leaves it for the agent that started this one with --parent", async () => {
    const output = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    const c = collaborators();
    await runSendCommand(["--to-client", "--parent", "PR", "opened"], c);
    expect(c.failures).toEqual([]);
    expect(c.sendToClient).toHaveBeenCalledWith({ to: { parent: true }, text: "PR opened", clientId: undefined,
      backend: hostBackend });
    expect(output.mock.calls[0][0]).toBe(
      `Left for the agent that started this one on computer ${receipt.clientId}: entry 00000000, queued. ` +
      `That computer delivers it to its agent's inbox when it next reads this backend.\n`);
  });

  it("says how many messages wait here for that agent and how old the oldest is (#4288)", async () => {
    const output = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    vi.spyOn(Date, "now").mockReturnValue(10_000_000);
    const c = collaborators();
    c.sendToClient = vi.fn(async () => ({ ...receipt, waiting: { count: 17, oldestCreatedAtMs: 10_000_000 - 12 * 60_000 } }));
    await runSendCommand(["--to-client", "claude-1", "hi"], c);
    expect(output.mock.calls[0][0]).toContain("17 messages wait here for claude-1, the oldest for 12m. See what became of it with dure send --to-client --status 00000000.");
    c.sendToClient = vi.fn(async () => ({ ...receipt, waiting: { count: 1, oldestCreatedAtMs: 10_000_000 } }));
    await runSendCommand(["--to-client", "claude-1", "hi"], c);
    expect(output.mock.calls[1][0]).not.toContain("wait here");
  });

  it("looks up what became of a message, without a reason, and sends nothing (#4288)", async () => {
    const output = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    vi.spyOn(Date, "now").mockReturnValue(10_000_000);
    const entryId = "a".repeat(32);
    const c = collaborators();
    c.targetBackend = vi.fn(async () => backend());
    const status = { schemaVersion: 1, entryId, clientId: receipt.clientId, createdAtMs: 10_000_000 - 3 * 3_600_000,
      expiresAtMs: 1e12 };
    const cases = [
      [{ state: "queued", waiting: { count: 2, oldestCreatedAtMs: 0 } },
        "is waiting, sent 3h ago. 2 messages wait here for the agent it names, the oldest for 2h.\n"],
      [{ state: "delivered", settledAtMs: 10_000_000 - 30_000 }, "was delivered 30s ago, sent 3h ago.\n"],
      ...["not_delivered", "expired", "unsupported"].map((state) =>
        [{ state, settledAtMs: 10_000_000 - 30_000 }, /^was not delivered 30s ago, sent 3h ago\.\nIt isn't tried again/]),
    ];
    const nextSteps = new Set();
    for (const [answer, said] of cases) {
      const request = vi.fn(async () => ({ result: { ...status, ...answer } }));
      c.readStatus = (asked) => messageStatus({ ...asked, environment: insideChatAgent, request });
      await runSendCommand(["--to-client", "--status", entryId], c);
      const printed = output.mock.calls.at(-1)[0];
      const beginning = `Message aaaaaaaa for computer ${receipt.clientId} `;
      expect(printed.startsWith(beginning)).toBe(true);
      const rest = printed.slice(beginning.length);
      if (typeof said === "string") expect(rest).toBe(said);
      else expect(rest).toMatch(said);
      expect(request.mock.calls[0][1]).toMatchObject({ operation: "client_outbox.status", body: { schemaVersion: 1, entryId } });
      await runSendCommand(["--to-client", "--status", entryId, "--json"], c);
      const { message } = JSON.parse(output.mock.calls.at(-1)[0]);
      expect(["waiting", "delivered", "not_delivered"]).toContain(message.state);
      expect(message.nextStep !== undefined, answer.state).toBe(message.state === "not_delivered");
      if (message.nextStep) {
        expect(printed.endsWith(`\n${message.nextStep}\n`)).toBe(true);
        nextSteps.add(message.nextStep);
      }
    }
    // One text for every reason: it names each route, and tells none apart (#4525).
    expect(nextSteps.size).toBe(1);
    const [nextStep] = nextSteps;
    for (const route of ["the command Dure gives in it for that, never one in its quoted text", "dure send --to-client --parent <text>",
      "use its Agent ID or project/name", "dure profiles messages <this backend's profile> on --scope any",
      "--client <computer ID>", "dure send --to-client --via <profile> <agent-id>"]) {
      expect(nextStep).toContain(route);
    }
    expect(c.failures).toEqual([]);
    expect(c.sendToClient).not.toHaveBeenCalled();
    c.readStatus = (asked) => messageStatus({ ...asked, request: vi.fn(async () => { throw remote("client_outbox_entry_not_found"); }) });
    await runSendCommand(["--to-client", "--status", entryId], c);
    expect(c.failures.at(-1)).toMatch(/keeps no message with that ID/);
    // Its failure never reads as a send that can be repeated.
    await runSendCommand(["--to-client", "--status", entryId, "--json"], c);
    const failed = JSON.parse(output.mock.calls.at(-1)[0]);
    expect(failed).toMatchObject({ kind: "dure.send.to_client.status", error: { code: "client_outbox_entry_not_found" } });
    expect(JSON.stringify(failed)).not.toMatch(/not_sent|Nothing was sent/);
    await runSendCommand(["--to-client", "--status", "aaaa"], c);
    expect(c.failures.at(-1)).toMatch(/6 or more characters/);
    for (const args of [[], [entryId, "hello"]]) {
      await runSendCommand(["--to-client", "--status", ...args], c);
      expect(c.failures.at(-1)).toMatch(/takes one entry ID/);
    }
  });

  it("finds a message by the beginning of its ID among those this agent sent (#4288)", async () => {
    const entryId = `e1e1e1e1${"0".repeat(24)}`;
    const request = vi.fn(async () => ({ result: { schemaVersion: 1, entryId, clientId: receipt.clientId, state: "delivered",
      createdAtMs: 1, expiresAtMs: 2, settledAtMs: 2 } }));
    const look = (options) => messageStatus({ entryId: "e1e1e1e1", backend: backend(), environment: insideChatAgent, request, ...options });
    await expect(look()).resolves.toMatchObject({ entryId, state: "delivered" });
    expect(request.mock.calls[0][1].body).toEqual({ schemaVersion: 1, entryId: "e1e1e1e1", sender: { agentId: "agent-work" } });
    // A whole ID names no sender, so an older backend takes it too.
    await look({ entryId });
    expect(request.mock.calls[1][1].body).toEqual({ schemaVersion: 1, entryId });
    await expect(look({ environment: {} })).rejects.toThrow(/Outside the agent that sent the message/);
    for (const [code, said] of [["client_outbox_request_invalid", /only by its whole entry ID/],
      ["client_outbox_entry_not_found", /No message this agent left, or more than one,/],
      ["client_outbox_sender_unknown", /doesn't know the agent/]]) {
      await expect(look({ request: vi.fn(async () => { throw remote(code); }) }), code).rejects.toThrow(said);
    }
  });

  it("refuses other commands' flags before send can leave a shortened message for a computer", async () => {
    vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    const c = collaborators();
    await runSendCommand(["--to-client", "claude-1", "run tests", "--project", "api"], c);
    expect(c.sendToClient).not.toHaveBeenCalled();
    expect(c.failures[0]).toContain("Unknown flag --project.");
  });

  it("refuses a Session deadline before leaving a shortened message for a computer", async () => {
    vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    const c = collaborators();
    await runSendCommand(["--to-client", "claude-1", "run tests", "--deadline-ms", "5000"], c);
    expect(c.sendToClient).not.toHaveBeenCalled();
    expect(c.failures[0]).toContain("--to-client takes no --deadline-ms");
  });

  it("refuses options that only an ordinary send has", async () => {
    for (const flag of ["--track", "--no-enter", "--ignore-draft", "--backend"]) {
      const c = collaborators();
      await runSendCommand(["--to-client", "claude-1", flag, "hi"], c);
      expect(c.failures[0], flag).toMatch(/--to-client takes no/);
      expect(c.sendToClient).not.toHaveBeenCalled();
    }
  });

  it.each([
    ["--to-client", "claude-1"], ["--to-client", "--parent"],
    ["--to-client", "--via", "gpu-box", "claude-7"],
  ])("checks message options before the outbox for %j", async (...target) => {
    vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    const typo = collaborators();
    await runSendCommand([...target, "hello", "--jsn"], typo);
    expect(typo.failures[0]).toContain("Unknown flag --jsn. Did you mean --json?");
    expect(typo.targetBackend).not.toHaveBeenCalled();
    expect(typo.sendToClient).not.toHaveBeenCalled();
    for (const message of [["--", "hello"], ["hello", "--"]]) {
      const c = collaborators();
      c.fail = vi.fn();
      await runSendCommand([...target, ...message, "--json"], c);
      expect(c.fail).toHaveBeenCalledWith("--json came after the message; put options before the message or before --", 2);
      expect(c.sendToClient).not.toHaveBeenCalled();
      expect(c.targetBackend).not.toHaveBeenCalled();
    }
    for (const [args, text] of [
      [["--json", "use --json here"], "use --json here"],
      [["use --json here", "--json"], "use --json here"],
      [["--json", "--", "-dash", "--unknown"], "-dash --unknown"],
    ]) {
      const c = collaborators();
      await runSendCommand([...target, ...args], c);
      expect(c.failures).toEqual([]);
      expect(c.sendToClient.mock.calls[0][0].text).toBe(text);
    }
  });

  it("refuses --wait-for-room on an ordinary send and on --to-client --status", async () => {
    const ordinary = collaborators();
    await runSendCommand(["claude-1", "--wait-for-room", "30m", "hi"], ordinary);
    expect(ordinary.failures[0]).toMatch(/--wait-for-room applies only to --to-client/);
    expect(ordinary.send).not.toHaveBeenCalled();
    expect(ordinary.sendToClient).not.toHaveBeenCalled();

    const status = collaborators();
    await runSendCommand(["--to-client", "--status", "aaaaaaaa", "--wait-for-room", "30m"], status);
    expect(status.failures[0]).toMatch(/takes one entry ID/);
    expect(status.sendToClient).not.toHaveBeenCalled();
  });

});

describe("dure send --to-client --wait-for-room (#4849)", () => {
  const fullError = (nowMs) => new BackendTransportError("backend_transport_remote_error", {
    details: remoteRefusalDetails({}, {
      code: "client_outbox_full",
      message: "full",
      details: { outboxFull: { limit: "recipient", count: 64, oldestCreatedAtMs: nowMs - 3_600_000, computerLastReadAtMs: nowMs - 5_000 } },
    }),
  });

  function virtualClock(startMs = 10_000_000) {
    let clockMs = startMs;
    const sleeps = [];
    const now = () => clockMs;
    const sleep = async (ms, signal) => {
      sleeps.push(ms);
      if (signal?.aborted) throw Object.assign(new Error("aborted"), { name: "AbortError" });
      clockMs += ms;
    };
    return { now, sleep, sleeps };
  }

  it("retries every 30s with the same identity until room opens, creating one entry and printing two stderr lines", async () => {
    const { now, sleep, sleeps } = virtualClock();
    const stderrLines = [];
    const tower = "711e9f4d".repeat(4);
    const created = [];
    let attempts = 0;
    const request = vi.fn(async (_profile, req) => {
      if (req.operation === "client_outbox.clients") {
        return { result: { schemaVersion: 1, clients: [{ clientId: tower, label: "tower" }] } };
      }
      attempts += 1;
      if (attempts < 3) throw fullError(now());
      created.push(req);
      return { result: { ...receipt, clientId: tower } };
    });

    const result = await sendToClient({
      to: { agent: "claude-1" }, text: "deliver once", clientId: "711e9f", waitForRoom: "30m",
      backend: backend(), environment: insideChatAgent, request, now, sleep,
      stderr: (line) => stderrLines.push(line),
    });

    expect(result).toEqual({ ...receipt, clientId: tower });
    expect(created).toHaveLength(1);
    expect(sleeps).toEqual([30_000, 30_000]);
    // Short --client prefix resolved once; every send carries the same requestId and clientId.
    const sends = request.mock.calls.filter(([, req]) => req.operation === "client_outbox.send").map(([, req]) => req);
    expect(request.mock.calls.filter(([, req]) => req.operation === "client_outbox.clients")).toHaveLength(1);
    expect(sends).toHaveLength(3);
    expect(sends[0].requestId).toMatch(/^[0-9a-f-]{36}$/);
    expect(new Set(sends.map((req) => req.requestId)).size).toBe(1);
    expect(new Set(sends.map((req) => req.body.clientId))).toEqual(new Set([tower]));
    expect(stderrLines).toEqual([
      "Outbox is full; waiting up to 30m for room (trying again every 30s).\n",
      "Room opened after 1m; message left.\n",
    ]);
  });

  const singleClient = [{ clientId: receipt.clientId, label: "desk" }];
  const withClients = (sendHandler, clients = singleClient) => vi.fn(async (profile, req, transport) => {
    if (req.operation === "client_outbox.clients") return { result: { schemaVersion: 1, clients } };
    return sendHandler(profile, req, transport);
  });

  it("stops when time is up with today's client_outbox_full refusal and exit code 1", async () => {
    const { now, sleep, sleeps } = virtualClock();
    const stderrLines = [];
    const output = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    const failures = [];
    const request = withClients(async () => { throw fullError(now()); });

    await runSendCommand(["--to-client", "claude-1", "--wait-for-room", "75s", "--json", "hello"], {
      parseOptions: parseOpts,
      loadRegistry: vi.fn(),
      resolveAgent: vi.fn(),
      send: vi.fn(),
      sendExactSession: vi.fn(),
      sendTracked: vi.fn(),
      sendDelivery: vi.fn(),
      targetBackend: vi.fn(async () => backend()),
      sendToClient: (opts) => sendToClient({ ...opts, environment: insideChatAgent, request, now, sleep,
        stderr: (line) => stderrLines.push(line) }),
      fail: (message, status = 1) => {
        failures.push({ message, status });
        stderrLines.push(`${message}\n`);
      },
      signal: new AbortController().signal,
    });

    expect(sleeps).toEqual([30_000, 30_000, 15_000]);
    const sends = request.mock.calls.filter(([, req]) => req.operation === "client_outbox.send");
    expect(sends).toHaveLength(3);
    expect(failures).toHaveLength(1);
    expect(failures[0].status).toBe(1);
    expect(failures[0].message).toContain("64 messages already wait for that agent");
    expect(failures[0].message).toContain("--wait-for-room 30m");
    expect(stderrLines).toHaveLength(2);
    expect(stderrLines[0]).toBe("Outbox is full; waiting up to 75s for room (trying again every 30s).\n");
    expect(stderrLines[1]).toContain("Nothing was sent.");
    expect(JSON.parse(output.mock.calls[0][0])).toMatchObject({
      apiVersion: "dure.send/v1",
      ok: false,
      error: { code: "client_outbox_full", deliveryState: "not_sent" },
    });
  });

  it("stops immediately on another refusal in the middle without retrying again", async () => {
    const { now, sleep, sleeps } = virtualClock();
    const stderrLines = [];
    let attempts = 0;
    const request = withClients(async () => {
      attempts += 1;
      if (attempts === 1) throw fullError(now());
      throw remote("client_outbox_no_linked_client");
    });

    await expect(sendToClient({
      to: { agent: "claude-1" }, text: "hello", waitForRoom: "30m", backend: backend(),
      environment: insideChatAgent, request, now, sleep, stderr: (line) => stderrLines.push(line),
    })).rejects.toMatchObject({ code: "client_outbox_no_linked_client", deliveryState: "not_sent" });

    expect(request.mock.calls.filter(([, req]) => req.operation === "client_outbox.send")).toHaveLength(2);
    expect(sleeps).toEqual([30_000]);
    expect(stderrLines).toEqual(["Outbox is full; waiting up to 30m for room (trying again every 30s).\n"]);

    // Unsupported recipient on an older computer fails immediately on attempt 1 without waiting.
    const unsupportedSleep = vi.fn();
    const unsupportedRequest = withClients(async () => { throw remote("client_outbox_recipient_unsupported"); });
    await expect(sendToClient({
      to: { agent: "dure lead" }, text: "hello", waitForRoom: "30m", backend: backend(),
      environment: insideChatAgent, request: unsupportedRequest, now, sleep: unsupportedSleep,
      stderr: () => {},
    })).rejects.toMatchObject({ code: "client_outbox_recipient_unsupported", deliveryState: "not_sent" });
    expect(unsupportedSleep).not.toHaveBeenCalled();
    expect(unsupportedRequest.mock.calls.filter(([, req]) => req.operation === "client_outbox.send")).toHaveLength(1);

    // Serialized --json refusal envelope preserves client_outbox_recipient_unsupported and not_sent.
    const output = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    const failures = [];
    await runSendCommand(["--to-client", "dure lead", "--json", "hello"], {
      parseOptions: parseOpts,
      loadRegistry: vi.fn(),
      resolveAgent: vi.fn(),
      send: vi.fn(),
      sendExactSession: vi.fn(),
      sendTracked: vi.fn(),
      sendDelivery: vi.fn(),
      targetBackend: vi.fn(async () => backend()),
      sendToClient: (opts) => sendToClient({ ...opts, environment: insideChatAgent, request: unsupportedRequest }),
      fail: (message, status = 1) => { failures.push({ message, status }); },
    });
    expect(failures).toHaveLength(1);
    expect(failures[0].status).toBe(1);
    expect(JSON.parse(output.mock.calls[0][0])).toMatchObject({
      apiVersion: "dure.send/v1",
      ok: false,
      error: {
        code: "client_outbox_recipient_unsupported",
        deliveryState: "not_sent",
        message: expect.stringContaining("Update Dure on that computer"),
      },
    });
  });

  it("never retries after a lost reply so a second entry cannot be created", async () => {
    const { now, sleep, sleeps } = virtualClock();
    const stderrLines = [];
    let attempts = 0;
    const request = withClients(async () => {
      attempts += 1;
      if (attempts === 1) throw fullError(now());
      // Simulated lost reply (timeout/EOF after backend may have stored the entry).
      throw new BackendTransportError("backend_transport_timeout", { message: "Backend timed out" });
    });

    const output = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    const failures = [];
    await runSendCommand(["--to-client", "claude-1", "--wait-for-room", "30m", "--json", "hello"], {
      parseOptions: parseOpts,
      loadRegistry: vi.fn(),
      resolveAgent: vi.fn(),
      send: vi.fn(),
      sendExactSession: vi.fn(),
      sendTracked: vi.fn(),
      sendDelivery: vi.fn(),
      targetBackend: vi.fn(async () => backend()),
      sendToClient: (opts) => sendToClient({ ...opts, environment: insideChatAgent, request, now, sleep,
        stderr: (line) => stderrLines.push(line) }),
      fail: (message, status = 1) => { failures.push({ message, status }); },
      signal: new AbortController().signal,
    });

    expect(request.mock.calls.filter(([, req]) => req.operation === "client_outbox.send")).toHaveLength(2);
    expect(sleeps).toEqual([30_000]);
    const report = JSON.parse(output.mock.calls[0][0]);
    expect(report).toMatchObject({
      apiVersion: "dure.send/v1",
      ok: false,
      error: { code: "backend_transport_timeout", deliveryState: "outcome_unknown" },
    });
    expect(failures[0].status).toBe(1);
  });

  it("stops cleanly when interrupted while waiting between attempts, with exit code 130 and not_sent", async () => {
    const controller = new AbortController();
    const { now } = virtualClock();
    const stderrLines = [];
    const request = withClients(async () => { throw fullError(now()); });
    const sleep = async (_ms, signal) => {
      controller.abort();
      if (signal?.aborted) throw Object.assign(new Error("aborted"), { name: "AbortError" });
    };

    const output = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    const failures = [];
    await runSendCommand(["--to-client", "claude-1", "--wait-for-room", "30m", "--json", "hello"], {
      parseOptions: parseOpts,
      loadRegistry: vi.fn(),
      resolveAgent: vi.fn(),
      send: vi.fn(),
      sendExactSession: vi.fn(),
      sendTracked: vi.fn(),
      sendDelivery: vi.fn(),
      targetBackend: vi.fn(async () => backend()),
      sendToClient: (opts) => sendToClient({ ...opts, environment: insideChatAgent, request, now, sleep,
        stderr: (line) => stderrLines.push(line) }),
      fail: (message, status = 1) => {
        failures.push({ message, status });
        stderrLines.push(`${message}\n`);
      },
      signal: controller.signal,
    });

    expect(request.mock.calls.filter(([, req]) => req.operation === "client_outbox.send")).toHaveLength(1);
    expect(failures).toEqual([{ message: "Stopped waiting for room. Nothing was sent.", status: 130 }]);
    expect(JSON.parse(output.mock.calls[0][0])).toMatchObject({
      ok: false,
      error: { code: "dure_send_interrupted", deliveryState: "not_sent" },
    });
    expect(stderrLines).toEqual([
      "Outbox is full; waiting up to 30m for room (trying again every 30s).\n",
      "Stopped waiting for room. Nothing was sent.\n",
    ]);
  });

  it("reports outcome_unknown and never retries when interrupted while a send is in flight", async () => {
    const controller = new AbortController();
    const { now, sleep } = virtualClock();
    const request = withClients(async () => {
      controller.abort();
      throw new BackendTransportError("backend_transport_aborted", { message: "aborted" });
    });

    await expect(sendToClient({
      to: { agent: "claude-1" }, text: "hello", waitForRoom: "30m", backend: backend(),
      environment: insideChatAgent, request, now, sleep, signal: controller.signal,
      stderr: () => {},
    })).rejects.toMatchObject({
      code: "dure_send_interrupted",
      deliveryState: "outcome_unknown",
      exitCode: 130,
    });
    expect(request.mock.calls.filter(([, req]) => req.operation === "client_outbox.send")).toHaveLength(1);
  });

  it("stays with the computer it was first meant for when another links during the wait without --client", async () => {
    const first = "4cce086b".repeat(4);
    const second = "711e9f4d".repeat(4);
    const { now, sleep: baseSleep } = virtualClock();
    let linked = [{ clientId: first, label: "first" }];
    const sleep = async (ms, signal) => {
      // First computer leaves and second becomes the only linked one during the wait.
      linked = [{ clientId: second, label: "second" }];
      return baseSleep(ms, signal);
    };
    let attempts = 0;
    const request = vi.fn(async (_profile, req) => {
      if (req.operation === "client_outbox.clients") return { result: { schemaVersion: 1, clients: linked } };
      attempts += 1;
      if (attempts === 1) throw fullError(now());
      if (!linked.some((c) => c.clientId === req.body.clientId)) throw remote("client_outbox_client_unknown");
      return { result: { ...receipt, clientId: req.body.clientId } };
    });

    await expect(sendToClient({
      to: { agent: "claude-1" }, text: "hello", waitForRoom: "30m", backend: backend(),
      environment: insideChatAgent, request, now, sleep, stderr: () => {},
    })).rejects.toMatchObject({
      code: "client_outbox_client_unknown",
      deliveryState: "not_sent",
      message: "The computer this message was waiting for no longer takes messages from this backend. Nothing was sent.",
    });

    const sends = request.mock.calls.filter(([, req]) => req.operation === "client_outbox.send");
    expect(sends).toHaveLength(2);
    expect(sends.map(([, req]) => req.body.clientId)).toEqual([undefined, first]);
    expect(request.mock.calls.filter(([, req]) => req.operation === "client_outbox.clients")).toHaveLength(2);
  });

  it("preserves the backend's parent computer choice on the first try when another computer is linked", async () => {
    const other = "711e9f4d".repeat(4);
    const { now, sleep, sleeps } = virtualClock();
    const request = vi.fn(async (_profile, req) => {
      if (req.operation === "client_outbox.clients") {
        return { result: { schemaVersion: 1, clients: [{ clientId: other, label: "other" }] } };
      }
      // Backend resolves the sender's parent computer when clientId is omitted
      // and refuses because that computer is not linked.
      if (req.body.clientId === undefined) throw remote("client_outbox_client_unknown");
      return { result: { ...receipt, clientId: req.body.clientId } };
    });

    await expect(sendToClient({
      to: { agent: "claude-1" }, text: "hello", waitForRoom: "30m", backend: backend(),
      environment: insideChatAgent, request, now, sleep, stderr: () => {},
    })).rejects.toMatchObject({
      code: "client_outbox_client_unknown",
      deliveryState: "not_sent",
    });

    const sends = request.mock.calls.filter(([, req]) => req.operation === "client_outbox.send");
    expect(sends).toHaveLength(1);
    expect(sends[0][1].body.clientId).toBeUndefined();
    expect(sleeps).toEqual([]);
  });

  it.each([
    ["zero linked computers initially", []],
    ["multiple linked computers initially", [
      { clientId: "4cce086b".repeat(4), label: "first" },
      { clientId: "711e9f4d".repeat(4), label: "second" },
    ]],
  ])("refuses to retry when a single stable computer cannot be established (%s)", async (_label, beforeClients) => {
    const { now, sleep, sleeps } = virtualClock();
    let reads = 0;
    const request = vi.fn(async (_profile, req) => {
      if (req.operation === "client_outbox.clients") {
        reads += 1;
        return { result: { schemaVersion: 1, clients: reads === 1 ? beforeClients : [{ clientId: "711e9f4d".repeat(4), label: "second" }] } };
      }
      throw fullError(now());
    });

    await expect(sendToClient({
      to: { agent: "claude-1" }, text: "hello", waitForRoom: "30m", backend: backend(),
      environment: insideChatAgent, request, now, sleep, stderr: () => {},
    })).rejects.toMatchObject({
      code: "client_outbox_full",
      deliveryState: "not_sent",
    });

    expect(request.mock.calls.filter(([, req]) => req.operation === "client_outbox.send")).toHaveLength(1);
    expect(sleeps).toEqual([]);
  });

  it("reports not_sent when the pre-send read-only clients lookup times out", async () => {
    const { now, sleep } = virtualClock();
    const output = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    const failures = [];
    const request = vi.fn(async (_profile, req) => {
      if (req.operation === "client_outbox.clients") {
        throw new BackendTransportError("backend_transport_timeout", { message: "Backend timed out" });
      }
      return { result: receipt };
    });

    await runSendCommand(["--to-client", "claude-1", "--wait-for-room", "30m", "--json", "hello"], {
      parseOptions: parseOpts,
      loadRegistry: vi.fn(),
      resolveAgent: vi.fn(),
      send: vi.fn(),
      sendExactSession: vi.fn(),
      sendTracked: vi.fn(),
      sendDelivery: vi.fn(),
      targetBackend: vi.fn(async () => backend()),
      sendToClient: (opts) => sendToClient({ ...opts, environment: insideChatAgent, request, now, sleep,
        stderr: () => {} }),
      fail: (message, status = 1) => { failures.push({ message, status }); },
      signal: new AbortController().signal,
    });

    expect(request.mock.calls.filter(([, req]) => req.operation === "client_outbox.send")).toHaveLength(0);
    expect(failures).toHaveLength(1);
    expect(failures[0].status).toBe(1);
    expect(JSON.parse(output.mock.calls[0][0])).toMatchObject({
      apiVersion: "dure.send/v1",
      ok: false,
      error: { code: "backend_transport_timeout", deliveryState: "not_sent" },
    });
  });

  it("keeps a whole --client ID resolved after client_outbox_full even if it matches shortForm", async () => {
    const first = "711e9f4d711e9f4d711e";
    const second = `${first}999999999999`;
    const { now, sleep } = virtualClock();
    let linked = [{ clientId: first, label: "first" }];
    let attempts = 0;
    const request = vi.fn(async (_profile, req) => {
      if (req.operation === "client_outbox.clients") return { result: { schemaVersion: 1, clients: linked } };
      attempts += 1;
      if (attempts === 1) {
        linked = [{ clientId: second, label: "second" }];
        throw fullError(now());
      }
      if (!linked.some((c) => c.clientId === req.body.clientId)) throw remote("client_outbox_client_unknown");
      return { result: { ...receipt, clientId: req.body.clientId } };
    });

    await expect(sendToClient({
      to: { agent: "claude-1" }, text: "hello", clientId: first, waitForRoom: "30m", backend: backend(),
      environment: insideChatAgent, request, now, sleep, stderr: () => {},
    })).rejects.toMatchObject({
      code: "client_outbox_client_unknown",
      deliveryState: "not_sent",
      message: "No computer with that ID takes messages from this backend. Nothing was sent.",
    });

    const sends = request.mock.calls.filter(([, req]) => req.operation === "client_outbox.send");
    expect(sends).toHaveLength(2);
    expect(sends.map(([, req]) => req.body.clientId)).toEqual([first, first]);
    expect(request.mock.calls.filter(([, req]) => req.operation === "client_outbox.clients")).toHaveLength(0);
  });

  it("does not send after waking past the deadline even if room is now available", async () => {
    let clockMs = 10_000_000;
    const now = () => clockMs;
    const stderrLines = [];
    const output = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    const failures = [];
    let attempts = 0;
    // First attempt is full; a second attempt would succeed if dispatched.
    const request = withClients(async () => {
      attempts += 1;
      if (attempts === 1) throw fullError(now());
      return { result: receipt };
    });
    // Simulate waking 3 hours late after a 30m wait.
    const sleep = async () => { clockMs += 3 * 3_600_000; };

    await runSendCommand(["--to-client", "claude-1", "--wait-for-room", "30m", "--json", "hello"], {
      parseOptions: parseOpts,
      loadRegistry: vi.fn(),
      resolveAgent: vi.fn(),
      send: vi.fn(),
      sendExactSession: vi.fn(),
      sendTracked: vi.fn(),
      sendDelivery: vi.fn(),
      targetBackend: vi.fn(async () => backend()),
      sendToClient: (opts) => sendToClient({ ...opts, environment: insideChatAgent, request, now, sleep,
        stderr: (line) => stderrLines.push(line) }),
      fail: (message, status = 1) => {
        failures.push({ message, status });
        stderrLines.push(`${message}\n`);
      },
      signal: new AbortController().signal,
    });

    expect(request.mock.calls.filter(([, req]) => req.operation === "client_outbox.send")).toHaveLength(1);
    expect(failures).toHaveLength(1);
    expect(failures[0].status).toBe(1);
    expect(failures[0].message).toContain("64 messages already wait for that agent");
    expect(JSON.parse(output.mock.calls[0][0])).toMatchObject({
      apiVersion: "dure.send/v1",
      ok: false,
      error: { code: "client_outbox_full", deliveryState: "not_sent" },
    });
    expect(stderrLines).toHaveLength(2);
  });

  it("reports not_sent when interrupted during fallback --client prefix lookup and preserves --json on --parent flag errors", async () => {
    const controller = new AbortController();
    const { now, sleep } = virtualClock();
    const request = vi.fn(async (_profile, req) => {
      if (req.operation === "client_outbox.send") throw remote("client_outbox_client_unknown");
      controller.abort();
      throw new BackendTransportError("backend_transport_aborted", { message: "aborted" });
    });

    await expect(sendToClient({
      to: { agent: "claude-1" }, text: "hello", clientId: "711e9f4d711e9f4d711e", waitForRoom: "30m",
      backend: backend(), environment: insideChatAgent, request, now, sleep, signal: controller.signal,
      stderr: () => {},
    })).rejects.toMatchObject({
      code: "dure_send_interrupted",
      deliveryState: "not_sent",
      exitCode: 130,
    });

    const output = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    const failures = [];
    await runSendCommand(["--to-client", "--parent", "--json", "--wait-for-room", "3h", "hi"], {
      parseOptions: parseOpts,
      loadRegistry: vi.fn(),
      resolveAgent: vi.fn(),
      send: vi.fn(),
      sendExactSession: vi.fn(),
      sendTracked: vi.fn(),
      sendDelivery: vi.fn(),
      targetBackend: vi.fn(async () => backend()),
      sendToClient: vi.fn(),
      fail: (message, status = 1) => { failures.push({ message, status }); },
    });
    expect(JSON.parse(output.mock.calls[0][0])).toMatchObject({
      apiVersion: "dure.send/v1",
      ok: false,
      error: { code: "dure_send_invalid_arguments", deliveryState: "not_sent" },
    });
    expect(failures[0].message).toMatch(/up to 2h/);
  });
});

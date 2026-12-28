import { afterEach, describe, expect, it, vi } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { remoteRefusalDetails } from "../cli/lib/backend-transport-error.mjs";
import { CLIENT_OUTBOX_CAPABILITY, extractToClient, messageStatus, sendToClient } from "../cli/lib/client-outbox-send.mjs";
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
    // An older backend doesn't say which limit it was.
    await expect(send(refusedWith("client_outbox_full"))).rejects.toThrow(/for that agent, for that computer, or from this agent/);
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
          "5s ago. Send this one again once some have gone. Nothing was sent." });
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
    expect(JSON.parse(output.mock.calls[0][0])).toEqual({ schemaVersion: 1, kind: "dure.send.to_client", agent: "claude-1", receipt });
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
      "use its Agent ID", "--client <computer ID>", "dure send --to-client --via <profile> <agent-id>"]) {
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

});

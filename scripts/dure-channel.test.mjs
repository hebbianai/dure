import { describe, expect, it, vi } from "vitest";
import { parseChannelCommand, runChannelCommand } from "../cli/lib/channel-command.mjs";
import {
  backendModuleCommand,
  runBackendModuleCommand,
} from "../cli/lib/backend-module-commands.mjs";
import { BackendProfileError } from "../cli/lib/backend-profiles.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";

const profile = { id: "local" };
const transportOptions = { maxResponseBytes: 1024 };
const notes = { id: "conv-notes", kind: "channel", visibility: "open", name: "notes", lastSeq: 2 };
const review = { id: "conv-review", kind: "channel", visibility: "private", name: "review", lastSeq: 0 };
const direct = { id: "conv-dm", kind: "dm", visibility: "private", lastSeq: 1 };

function page(items, next) {
  return {
    schemaVersion: 1,
    answer: {
      answer: "conversations",
      with: { items: items.map(([conversation, unread]) => ({
        conversation, lastReadSeq: 0, unread, mentions: 0,
      })), ...(next ? { next } : {}) },
    },
  };
}

/** A backend that answers each request with the next of `answers`. */
function backend(...answers) {
  const requestBackend = vi.fn(async () => {
    const answer = answers.shift();
    if (answer instanceof Error) throw answer;
    return { result: answer };
  });
  return {
    requestBackend,
    resolveBackend: vi.fn(async () => ({ profile, transportOptions })),
    output: vi.fn(),
    errorOutput: vi.fn(),
    newRequestId: () => "cli-request-1",
  };
}

function sent(requestBackend, call) {
  const [to, request, options] = requestBackend.mock.calls[call];
  expect(to).toBe(profile);
  expect(options).toBe(transportOptions);
  expect(request.requiredCapabilities).toEqual(["team.v1"]);
  return request;
}

describe("dure channel", () => {
  it("lists the agent's authorized direct conversation with its usable id", async () => {
    const io = backend(page([[notes, 0], [direct, 1]]));
    expect(await runChannelCommand(["list"], { ...io, environment: { DURE_AGENT_ID: "agent-lead" } })).toBe(0);
    expect(io.output).toHaveBeenCalledWith("#notes\nThe person  conv-dm  1 unread");
    expect(sent(io.requestBackend, 0).body.agent).toEqual({ agentId: "agent-lead" });
  });

  it.each(["0", "51", "-1", "2.5", "1e2"])("refuses a recent-page bound of %s", last => {
    expect(() => parseChannelCommand(["read", "conv-dm", "--last", last])).toThrow(/1 to 50/u);
  });

  it("refuses combining a recent-page bound with a message number", () => {
    expect(() => parseChannelCommand(["read", "conv-dm", "1", "--last", "5"])).toThrow(/without a message number/u);
  });

  it("reads recent direct messages and receipts as the calling agent through MessagePage", async () => {
    const messages = [{ seq: 3, author: "person", body: "A question", createdAtMs: 3 }];
    const receipts = [{ seq: 3, status: "read" }];
    const io = backend(page([[direct, 1]]),
      { answer: { answer: "messages", with: { messages, receipts, more: true } } },
      { agents: [] }, { reply: { reply: "done" } });
    expect(await runChannelCommand(["read", "conv-dm", "--last", "50", "--json"], {
      ...io, environment: { DURE_AGENT_ID: "agent-lead" },
    })).toBe(0);
    expect(sent(io.requestBackend, 1).body).toEqual({ schemaVersion: 1, agent: { agentId: "agent-lead" },
      query: { read: "messages", conversation: "conv-dm", range: "latest", limit: 50 } });
    expect(JSON.parse(io.output.mock.calls[0][0])).toMatchObject({ more: true, receipts,
      messages: [{ ...messages[0], receipt: "read" }] });
    expect(sent(io.requestBackend, 3).body.command).toEqual({ do: "mark_read", conversation: "conv-dm", seq: 3 });
  });

  it("does not read a direct conversation absent from the agent's authorized list", async () => {
    const io = backend(page([[direct, 0]]));
    expect(await runChannelCommand(["read", "another-dm", "--last", "5"], {
      ...io, environment: { DURE_AGENT_ID: "agent-lead" },
    })).toBe(2);
    expect(io.requestBackend).toHaveBeenCalledTimes(1);
  });

  it("lists unanswered personal messages through the ordinary message-page query", async () => {
    const io = backend(
      { answer: { answer: "recent", with: { items: [{ conversation: "conv-dm", with: [{ principal: "prn-agent", kind: "agent", agentId: "agent-1", name: "Worker" }] }] } } },
      { answer: { answer: "messages", with: { messages: [{ seq: 1, author: "person", body: "Please check" }], receipts: [{ seq: 1, status: "read" }], more: false } } },
    );
    expect(await runChannelCommand(["unanswered"], { ...io, environment: {} })).toBe(0);
    expect(io.output).toHaveBeenCalledWith("Worker: 1 unanswered\n  1  Read  Please check");
    expect(sent(io.requestBackend, 1).body).toEqual({ schemaVersion: 1, query: { read: "messages", conversation: "conv-dm", range: "latest", limit: 50 } });
  });
  it("is a command of its own module, with help that asks no backend", async () => {
    expect(backendModuleCommand("channel", ["list"])).toEqual({ name: "channel", args: ["list"] });
    expect(backendModuleCommand("help", ["channel"])).toEqual({ name: "channel", args: ["--help"] });
    const written = [];
    const resolveBackend = vi.fn();
    const options = { resolveBackend, output: (text) => written.push(text) };
    expect(await runChannelCommand(["--help"], options)).toBe(0);
    expect(written[0]).toMatch(/^dure channel/u);
    const errors = [];
    const bogus = backendModuleCommand("channel", ["post", "notes"]);
    expect(await runBackendModuleCommand(bogus, { resolveBackend }, (text) => errors.push(text))).toBe(2);
    expect(errors[0]).toMatch(/^Write what to post\./u);
    expect(resolveBackend).not.toHaveBeenCalled();
  });

  it.each([
    [["list", "notes"], /takes no channel/u],
    [["post"], /Name the channel/u],
    [["post", "notes", "  "], /Write what to post/u],
    [["post", "notes", "--reply-to", "0", "hi"], /--reply-to needs the number/u],
    [["post", "notes", "--reply-to", "2x", "hi"], /--reply-to needs the number/u],
    [["post", "notes", "--request-id", "-bad", "hi"], /--request-id takes/u],
    [["post", "notes", "--json", "--json", "hi"], /--json was given twice/u],
    [["list", "--reply-to", "1"], /Unknown option --reply-to/u],
    [["mark"], /^Unknown dure channel command: mark\. See dure channel --help\.$/u],
    [["send", "notes", "text"], /^Use dure channel post CHANNEL TEXT to send a message\.$/u],
    [["read"], /Name the channel to read in/u],
    [["read", "notes"], /needs the number of one message/u],
    [["read", "notes", "0"], /needs the number of one message/u],
    [["read", "notes", "1", "2"], /needs the number of one message/u],
    [["read", "notes", "1", "--reply-to", "1"], /Unknown option --reply-to/u],
    [["post", "notes", "--mention", " ", "hi"], /--mention needs an agent's name/u],
  ])("refuses %j before reaching a backend", (args, message) => {
    expect(() => parseChannelCommand(args)).toThrow(message);
  });

  it("lists the channels the person reads, page by page, and no direct conversation", async () => {
    const answers = backend(page([[notes, 2], [direct, 1]], "conv-dm"), page([[review, 0]]));
    expect(await runChannelCommand(["list", "--backend", "local"], { ...answers, environment: {} })).toBe(0);
    expect(answers.resolveBackend).toHaveBeenCalledWith({ backend: "local", backendSpecified: true });
    expect(sent(answers.requestBackend, 0)).toEqual({
      operation: "team.personal_query",
      body: { schemaVersion: 1, query: { read: "conversations", limit: 50 } },
      requiredCapabilities: ["team.v1"],
    });
    expect(sent(answers.requestBackend, 1).body.query).toEqual({
      read: "conversations",
      limit: 50,
      after: "conv-dm",
    });
    expect(answers.output).toHaveBeenCalledExactlyOnceWith("#notes  2 unread\n#review");
  });

  it("lists as JSON", async () => {
    const answers = backend(page([[notes, 2]]));
    expect(await runChannelCommand(["list", "--json"], { ...answers, environment: {} })).toBe(0);
    expect(JSON.parse(answers.output.mock.calls[0][0])).toEqual({
      channels: [{ id: "conv-notes", name: "notes", visibility: "open", lastSeq: 2, unread: 2 }],
    });
  });

  it.each([
    ["an agent's own tool shell", { DURE_AGENT_ID: "agent-lead" }, { agentId: "agent-lead" }],
    [
      "a Session an agent runs in",
      { HMUX_SESSION_ID: "session-1", HMUX_WORKSPACE_ID: "workspace-1" },
      { session: { sessionId: "session-1", workspaceId: "workspace-1" } },
    ],
  ])("posts from %s as that agent", async (_, environment, agent) => {
    const posted = { schemaVersion: 1, reply: { reply: "posted", seq: 3 } };
    const answers = backend(page([[notes, 0]]), posted);
    const args = ["post", "#notes", "--reply-to", "1", "the", "tests", "pass"];
    expect(await runChannelCommand(args, { ...answers, environment })).toBe(0);
    expect(sent(answers.requestBackend, 0).body.agent).toEqual(agent);
    expect(sent(answers.requestBackend, 1)).toEqual({
      operation: "team.personal_command",
      body: {
        schemaVersion: 1,
        command: {
          do: "post",
          conversation: "conv-notes",
          thread: 1,
          body: "the tests pass",
          clientId: "cli-request-1",
        },
        agent,
      },
      requiredCapabilities: ["team.v1"],
    });
    expect(answers.output).toHaveBeenCalledExactlyOnceWith("Posted message 3 in #notes.");
  });

  it("posts as the person anywhere else, by the channel's id, once per request id", async () => {
    const posted = { schemaVersion: 1, reply: { reply: "posted", seq: 4 } };
    const answers = backend(page([[notes, 0]]), posted);
    const args = ["post", "conv-notes", "--request-id", "retry-1", "--json", "thanks"];
    expect(await runChannelCommand(args, { ...answers, environment: {} })).toBe(0);
    const command = sent(answers.requestBackend, 1).body;
    expect(command.agent).toBeUndefined();
    expect(command.command.clientId).toBe("retry-1");
    expect(JSON.parse(answers.output.mock.calls[0][0])).toEqual({
      channel: { id: "conv-notes", name: "notes", visibility: "open", lastSeq: 2 },
      seq: 4,
      requestId: "retry-1",
    });
  });

  it("posts nothing to a channel the speaker doesn't read", async () => {
    const answers = backend(page([[notes, 0]]));
    expect(await runChannelCommand(["post", "elsewhere", "hi"], { ...answers, environment: {} })).toBe(2);
    expect(answers.requestBackend).toHaveBeenCalledTimes(1);
    expect(answers.errorOutput.mock.calls[0][0]).toMatch(/^No channel elsewhere is yours to read\./u);
  });

  it("says so when this backend refuses an agent its person didn't add", async () => {
    const answers = backend({ schemaVersion: 1, refusedAtHome: "not_registered" });
    const environment = { DURE_AGENT_ID: "agent-lead" };
    expect(await runChannelCommand(["list"], { ...answers, environment })).toBe(2);
    expect(answers.errorOutput.mock.calls[0][0]).toMatch(/not in your personal workspace\. Add it/u);
  });

  it("says a request id was spent on another channel", async () => {
    const answers = backend(page([[notes, 0]]), { schemaVersion: 1, refused: { refused: "client_id_reused" } });
    const args = ["post", "notes", "--request-id", "retry-1", "hi"];
    expect(await runChannelCommand(args, { ...answers, environment: {} })).toBe(2);
    expect(answers.errorOutput.mock.calls[0][0]).toMatch(/^That --request-id was already used/u);
  });

  it("names what the workspace refused", async () => {
    const refused = { schemaVersion: 1, refused: { refused: "feature_missing", why: { feature: "x.v1" } } };
    const answers = backend(page([[notes, 0]]), refused);
    expect(await runChannelCommand(["post", "notes", "--json", "hi"], { ...answers, environment: {} })).toBe(2);
    expect(JSON.parse(answers.output.mock.calls[0][0]).error).toEqual({
      code: "feature_missing",
      message: 'Your personal workspace refused it (feature_missing: {"feature":"x.v1"}).',
      requestId: "cli-request-1",
    });
  });

  it.each([
    ["team_personal_off", /is off on this backend\. Turn it on/u],
    ["team_agent_unknown", /runs an agent this backend doesn't have/u],
    ["team_not_hosted", /isn't the one that serves your personal workspace/u],
  ])("explains the backend's %s", async (code, message) => {
    const error = new BackendTransportError("backend_transport_remote_error", {
      details: { code, disposition: "terminal" },
    });
    const answers = backend(error);
    expect(await runChannelCommand(["list"], { ...answers, environment: {} })).toBe(2);
    expect(answers.errorOutput.mock.calls[0][0]).toMatch(message);
  });

  it("tells an older backend apart", async () => {
    const error = new BackendTransportError("backend_transport_capability_missing", {
      details: { capability: "team.v1" },
    });
    const answers = backend(error);
    expect(await runChannelCommand(["list"], { ...answers, environment: {} })).toBe(2);
    expect(answers.errorOutput.mock.calls[0][0]).toMatch(/^This backend is too old for dure channel \(team\.v1\)\./u);
  });

  it("posts unrelated dashes and an option quoted inside text after --", async () => {
    const posted = { schemaVersion: 1, reply: { reply: "posted", seq: 5 } };
    const answers = backend(page([[notes, 0]]), posted);
    const args = ["post", "notes", "--", "--force", "broke", "it --help"];
    expect(await runChannelCommand(args, { ...answers, environment: {} })).toBe(0);
    expect(sent(answers.requestBackend, 1).body.command.body).toBe("--force broke it --help");
    expect(() => parseChannelCommand(["post", "notes", "--force"])).toThrow(/^Unknown option --force\./u);
  });

  it("says a post's request id when its answer didn't come back, not when the backend refused it or before it was sent", async () => {
    const lost = () => new BackendTransportError("backend_transport_timeout");
    const answers = backend(page([[notes, 0]]), lost());
    expect(await runChannelCommand(["post", "notes", "hi"], { ...answers, environment: {} })).toBe(2);
    expect(answers.errorOutput.mock.calls[0][0]).toMatch(
      / It may have been posted: send it again from the same shell with --request-id cli-request-1 to post it once\.$/u,
    );
    const turnedOff = new BackendTransportError("backend_transport_remote_error", {
      details: { code: "team_personal_off", disposition: "terminal" },
    });
    const refused = backend(page([[notes, 0]]), turnedOff);
    expect(await runChannelCommand(["post", "notes", "hi"], { ...refused, environment: {} })).toBe(2);
    expect(refused.errorOutput.mock.calls[0][0]).not.toMatch(/may have been posted/u);

    const json = backend(page([[notes, 0]]), lost());
    expect(await runChannelCommand(["post", "notes", "--json", "hi"], { ...json, environment: {} })).toBe(2);
    const { error } = JSON.parse(json.output.mock.calls[0][0]);
    expect(error).toMatchObject({ code: "backend_transport_timeout", requestId: "cli-request-1" });

    const unlisted = backend(lost());
    expect(await runChannelCommand(["post", "notes", "--json", "hi"], { ...unlisted, environment: {} })).toBe(2);
    expect(JSON.parse(unlisted.output.mock.calls[0][0]).error.requestId).toBeUndefined();
  });

  it("names the agents a post didn't reach and the limit that stopped it", async () => {
    const notDelivered = [
      { agent: "p-lead", limit: "conversation.agent_run" },
      { agent: "p-docs", limit: "conversation.agent_run" },
    ];
    const posted = { schemaVersion: 1, reply: { reply: "posted", seq: 6, notDelivered } };
    const answers = backend(page([[notes, 0]]), posted);
    expect(await runChannelCommand(["post", "notes", "@all"], { ...answers, environment: {} })).toBe(0);
    expect(answers.output).toHaveBeenCalledExactlyOnceWith(
      "Posted message 6 in #notes. 2 agents it names were not reached: a limit stopped it (conversation.agent_run).",
    );

    const json = backend(page([[notes, 0]]), posted);
    expect(await runChannelCommand(["post", "notes", "--json", "@all"], { ...json, environment: {} })).toBe(0);
    expect(JSON.parse(json.output.mock.calls[0][0]).notDelivered).toEqual(notDelivered);
  });

  it("names a backend that isn't there as such, not as one it couldn't reach", async () => {
    const answers = backend();
    answers.resolveBackend.mockResolvedValue({ error: new BackendProfileError("backend_profiles_selection_not_found") });
    const args = ["list", "--backend", "typo", "--json"];
    expect(await runChannelCommand(args, { ...answers, environment: {} })).toBe(2);
    expect(answers.requestBackend).not.toHaveBeenCalled();
    expect(JSON.parse(answers.output.mock.calls[0][0]).error.code).toBe("backend_profiles_selection_not_found");
  });

  describe("mentions and reading", () => {
    const registry = {
      agents: [
        { id: "agent-rev", name: "claude-1", displayName: "reviewer", project: "dure" },
        { id: "agent-docs", name: "claude-2", displayName: "docs", project: "dure" },
        { id: "agent-docs-web", name: "claude-3", displayName: "docs", project: "web" },
        { id: "agent-away", name: "claude-4", displayName: "away", project: "dure" },
      ],
    };
    const loadRegistry = () => registry;
    const agents = (...found) => ({
      schemaVersion: 1,
      agents: found.map(([agentId, principal]) => ({ agentId, principal })),
    });
    const messages = (...found) => ({
      schemaVersion: 1,
      answer: { answer: "messages", with: { messages: found, more: false } },
    });
    const message = (seq, author, body, more = {}) => ({
      id: `msg-${seq}`,
      conversation: "conv-notes",
      seq,
      author,
      onBehalfOf: [],
      body,
      mentions: [],
      clientId: `c-${seq}`,
      createdAtMs: 1_000 + seq,
      replies: 0,
      ...more,
    });
    const done = { schemaVersion: 1, reply: { reply: "done" } };

    it("names agents by the names every dure command knows them by", async () => {
      const posted = { schemaVersion: 1, reply: { reply: "posted", seq: 7 } };
      const answers = backend(page([[notes, 0]]), agents(["agent-rev", "prn-rev"], ["agent-docs", "prn-docs"]), posted);
      const args = ["post", "notes", "--mention", "reviewer", "--mention", "dure/docs", "--mention", "agent-rev", "please", "look"];
      const environment = { DURE_AGENT_ID: "agent-lead" };
      expect(await runChannelCommand(args, { ...answers, environment, loadRegistry })).toBe(0);
      // Which agents are in is the person's own question: it names no speaker.
      expect(sent(answers.requestBackend, 1)).toEqual({
        operation: "team.personal_agents",
        body: { schemaVersion: 1, agents: ["agent-rev", "agent-docs"], principals: [] },
        requiredCapabilities: ["team.v1"],
      });
      const post = sent(answers.requestBackend, 2).body;
      expect(post.agent).toEqual({ agentId: "agent-lead" });
      expect(post.command).toMatchObject({ do: "post", body: "please look", mentions: ["prn-rev", "prn-docs"] });
    });

    it.each([
      [["--mention", "nobody"], /^No agent nobody\. dure ls lists them\./u, 1],
      [["--mention", "docs"], /^docs names 2 agents\. Name one as project\/name, or by its ID\./u, 1],
      [["--mention", "away"], /^away is not in your personal workspace\. Add it/u, 2],
    ])("posts nothing when %j finds no one agent that is in", async (mention, message, calls) => {
      const answers = backend(page([[notes, 0]]), agents());
      const args = ["post", "notes", ...mention, "hi"];
      expect(await runChannelCommand(args, { ...answers, environment: {}, loadRegistry })).toBe(2);
      expect(answers.requestBackend).toHaveBeenCalledTimes(calls);
      expect(answers.errorOutput.mock.calls[0][0]).toMatch(message);
    });

    it("reads a mention with its thread, cut short, and marks it read for the speaker", async () => {
      const long = "x".repeat(600);
      const answers = backend(
        page([[notes, 0]]),
        messages(message(17, "prn-person", "@reviewer which commit?", { threadRoot: 12 })),
        messages(message(12, "prn-rev", "status: build is green", { replies: 5 })),
        messages(
          message(15, "prn-docs", long, { threadRoot: 12 }),
          message(16, "prn-rev", "one\ntwo", { threadRoot: 12 }),
          message(17, "prn-person", "@reviewer which commit?", { threadRoot: 12 }),
        ),
        agents(["agent-rev", "prn-rev"], ["agent-docs", "prn-docs"]),
        done,
      );
      const environment = { DURE_AGENT_ID: "agent-rev" };
      expect(await runChannelCommand(["read", "#notes", "17"], { ...answers, environment, loadRegistry })).toBe(0);
      const asked = answers.requestBackend.mock.calls.map(([, request]) => request.body.query ?? request.body);
      expect(asked.slice(1, 4)).toEqual([
        { read: "messages", conversation: "conv-notes", range: { after: 16 }, limit: 1 },
        { read: "messages", conversation: "conv-notes", range: { after: 11 }, limit: 1 },
        { read: "thread", conversation: "conv-notes", root: 12, range: "latest", limit: 3 },
      ]);
      expect(asked[4]).toEqual({ schemaVersion: 1, agents: [], principals: ["prn-rev", "prn-docs", "prn-person"] });
      expect(sent(answers.requestBackend, 5).body).toEqual({
        schemaVersion: 1,
        command: { do: "mark_read", conversation: "conv-notes", seq: 17 },
        agent: { agentId: "agent-rev" },
      });
      const text = answers.output.mock.calls[0][0];
      expect(text.split("\n")).toEqual([
        "#notes, message 17, in the thread of message 12 (2 earlier replies not shown):",
        "  12  reviewer: status: build is green",
        `  15  docs: ${"x".repeat(477)}…`,
        "  16  reviewer: one",
        "      two",
        "→ 17  the user: @reviewer which commit?",
      ]);
    });

    it("reads a first message as itself, as JSON with every text whole", async () => {
      const answers = backend(
        page([[notes, 0]]),
        messages(message(3, "prn-person", "anyone?")),
        agents(),
        done,
      );
      expect(await runChannelCommand(["read", "notes", "3", "--json"], { ...answers, environment: {}, loadRegistry })).toBe(0);
      expect(JSON.parse(answers.output.mock.calls[0][0])).toEqual({
        channel: { id: "conv-notes", name: "notes", visibility: "open", lastSeq: 2 },
        seq: 3,
        thread: 3,
        earlier: 0,
        messages: [{ seq: 3, author: { principal: "prn-person", name: "you" }, body: "anyone?", createdAtMs: 1_003 }],
      });
      expect(sent(answers.requestBackend, 3).body.command).toEqual({ do: "mark_read", conversation: "conv-notes", seq: 3 });
    });

    it("names an agent the app doesn't list by its short ID, and --json by its whole ID (#2924)", async () => {
      const unlisted = `agent-${"970661a0".repeat(4)}`;
      const read = async (json) => {
        const answers = backend(page([[notes, 0]]), messages(message(3, "prn-away", "anyone?")),
          agents([unlisted, "prn-away"]), done);
        expect(await runChannelCommand(["read", "notes", "3", ...json], { ...answers, environment: {}, loadRegistry })).toBe(0);
        return answers.output.mock.calls[0][0];
      };
      expect((await read([])).split("\n").at(-1)).toBe("→ 3  970661a0: anyone?");
      expect(JSON.parse(await read(["--json"])).messages[0].author).toMatchObject({ name: unlisted });
    });

    it("says there is no such message, and marks nothing", async () => {
      const answers = backend(page([[notes, 0]]), messages(message(10, "prn-person", "later")));
      expect(await runChannelCommand(["read", "notes", "9"], { ...answers, environment: {}, loadRegistry })).toBe(2);
      expect(answers.requestBackend).toHaveBeenCalledTimes(2);
      expect(answers.errorOutput.mock.calls[0][0]).toBe("There is no message 9 in #notes.");
    });
  });
});


describe("channel post message option placement", () => {
  it.each(["--json", "--reply-to", "--mention", "--request-id", "--backend", "--help", "-h"])(
    "refuses trailing %s without reaching the backend", async (flag) => {
      const calls = backend();
      const errors = [];
      for (const message of [["--", "hello"], ["hello", "--"]]) {
        const command = backendModuleCommand("channel", ["post", "notes", ...message, flag]);
        expect(await runBackendModuleCommand(command, calls, (text) => errors.push(text))).toBe(2);
      }
      expect(errors).toEqual(Array(2).fill(`${flag} came after the message; put options before the message or before --`));
      expect(calls.resolveBackend).not.toHaveBeenCalled();
      expect(calls.requestBackend).not.toHaveBeenCalled();
    });

  it.each([
    [["--json", "use --json here"], "use --json here"],
    [["use --json here", "--json"], "use --json here"],
    [["--json", "--", "-dash", "--unknown"], "-dash --unknown"],
  ])("posts literal message text with parsed options: %j", async (args, text) => {
    const calls = backend(page([[notes, 0]]), { schemaVersion: 1, reply: { reply: "posted", seq: 3 } });
    expect(await runChannelCommand(["post", "notes", ...args], { ...calls, environment: {} })).toBe(0);
    expect(sent(calls.requestBackend, 1).body.command.body).toBe(text);
  });
});

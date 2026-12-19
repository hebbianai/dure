import { describe, expect, it, vi } from "vitest";
import { parseChannelCommand, runChannelCommand } from "../cli/lib/channel-command.mjs";
import {
  backendModuleCommand,
  runBackendModuleCommand,
} from "../cli/lib/backend-module-commands.mjs";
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
    [["post", "notes", "hi", "--reply-to", "0"], /--reply-to needs the number/u],
    [["post", "notes", "hi", "--reply-to", "2x"], /--reply-to needs the number/u],
    [["post", "notes", "hi", "--request-id", "-bad"], /--request-id takes/u],
    [["post", "notes", "hi", "--json", "--json"], /--json was given twice/u],
    [["list", "--reply-to", "1"], /Unknown option --reply-to/u],
    [["read"], /Unknown dure channel command: read/u],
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
    const args = ["post", "#notes", "the", "tests", "pass", "--reply-to", "1"];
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
    const args = ["post", "conv-notes", "thanks", "--request-id", "retry-1", "--json"];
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
    const args = ["post", "notes", "hi", "--request-id", "retry-1"];
    expect(await runChannelCommand(args, { ...answers, environment: {} })).toBe(2);
    expect(answers.errorOutput.mock.calls[0][0]).toMatch(/^That --request-id was already used/u);
  });

  it("names what the workspace refused", async () => {
    const refused = { schemaVersion: 1, refused: { refused: "feature_missing", why: { feature: "x.v1" } } };
    const answers = backend(page([[notes, 0]]), refused);
    expect(await runChannelCommand(["post", "notes", "hi", "--json"], { ...answers, environment: {} })).toBe(2);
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
});

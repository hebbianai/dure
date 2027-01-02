import { afterEach, describe, expect, it, vi } from "vitest";
import { currentAgentSessionSuccessor } from "../cli/lib/agent-current-session.mjs";
import { WAKE_MESSAGE_CAPABILITY } from "../cli/lib/agent-runtime-command.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { parseOpts } from "../cli/lib/cli-options.mjs";
import { matchingAgents } from "../cli/lib/client-registry.mjs";
import { runSendCommand } from "../cli/lib/send-command.mjs";
import { sessionExitedError } from "../cli/lib/send-target-session.mjs";
import { limitResetTime } from "../cli/lib/usage-pace.mjs";
import { SLEEP, refusal, runOf, runtimeOf, sendBackend, sessionRow } from "./fixtures/send-backend.mjs";

// `dure send` to an agent that rests in its terminal: its backend wakes it for
// the message, whether the app's Agent list still names the Session it ended
// when it began to rest, or only the backend's Run record names it (#3928).

afterEach(() => vi.restoreAllMocks());

const WAKE = "agent_runtime.wake";
const HEADER = "[dure send · unregistered]";
const resting = { interactionProfile: "native_cli", state: "dormant", projectId: "qa",
  sessionId: "session-new", workspaceId: "workspace-new" };
const registered = { id: "agent-term", name: "worker", project: "qa", sessionId: "session-old",
  runtimeBinding: { runtime: "hmux_managed_v1", source: "local", hostId: "local", sessionId: "session-old",
    workspaceId: "workspace-old" } };
const wakeCommand = "dure runtime wake agent-term --operation-id sleep-1 --expected-revision 2 --backend local";

/** runSendCommand as dure.mjs wires it. `worker` rests on its backend;
 * `listed`, the app's list still names the Session it had. */
async function command(args, { listed, delivery = null, f } = {}) {
  const backend = f ?? restingBackend();
  const stdout = vi.spyOn(process.stdout, "write").mockClear().mockImplementation(() => true);
  const stderr = vi.spyOn(process.stderr, "write").mockClear().mockImplementation(() => true);
  const failures = [];
  const toSession = async (sessionId, _text, opts) => {
    if (typeof sessionId !== "string") throw sessionExitedError("session-old");
    return { sessionId, workspaceId: opts.workspace, receipt: { kind: "durable_message", interactionId: "message.1",
      receiptPath: "/private/message.1.json", deliveries: [] } };
  };
  const c = {
    parseOptions: parseOpts, loadRegistry: () => ({ agents: listed ? [registered] : [] }),
    resolveAgent: (registry, query) => matchingAgents(registry, query)[0] ?? query,
    send: vi.fn(async () => { throw sessionExitedError("session-old"); }),
    sendExactSession: vi.fn(), sendTracked: vi.fn(toSession), sendDelivery: vi.fn(async () => delivery),
    targetBackend: async () => backend.backend, requestBackend: backend.requestBackend,
    findSuccessor: (agent) => currentAgentSessionSuccessor({ agent, resolveBackend: async () => backend.backend,
      requestBackend: backend.requestBackend }),
    fail: (message) => failures.push(message), environment: {},
  };
  await runSendCommand(args, c);
  return { ...c, failures, printed: stdout.mock.calls.join(""), notes: stderr.mock.calls.join(""),
    wakes: backend.requests.filter((request) => request.operation === WAKE) };
}

const restingBackend = (answers = {}) => sendBackend({ agents: { "agent-term": { ...resting } },
  runs: [runOf({ agentId: "agent-term", name: "worker", workspaceId: "workspace-new" })], answers });

const lost = new BackendTransportError("backend_transport_timeout");

describe.each([["the app lists", true], ["only its backend names", false]])(
  "dure send to a resting terminal agent %s", (_case, listed) => {
    const name = listed ? "qa/worker" : "worker";

    it("gives its backend the message in the one request that wakes it", async () => {
      const c = await command(["worker", "--json", "hello"], { listed });
      expect(c.failures).toEqual([]);
      expect(c.wakes).toMatchObject([{ requiredCapabilities: [WAKE, WAKE_MESSAGE_CAPABILITY], body: {
        agentId: "agent-term", operationId: SLEEP.operationId, expectedJournalRevision: SLEEP.journalRevision,
        message: { kind: "given", title: HEADER, text: "hello" } } }]);
      expect(JSON.parse(c.printed)).toEqual({ apiVersion: "dure.send/v1", ok: true,
        target: { agentId: "agent-term", sessionId: "session-new", workspaceId: "workspace-new" },
        receipt: { kind: "resting_agent", delivery: "sent" },
        timeline: { stage: "woke", queuedAtMs: null,
          wake: { state: "triggered", atMs: null, reasonCode: null },
          wokeAtMs: null, readAtMs: null, acknowledgedAtMs: null } });
      expect(c.sendTracked).not.toHaveBeenCalled();
      expect(c.sendExactSession).not.toHaveBeenCalled();
    });

    it("says in words that the message woke it", async () => {
      const c = await command(["worker", "hello"], { listed });
      expect(c.printed).toContain("worker was resting · woken with your message; use --track to learn when it is read\n");
    });

    it.each([["--track", ["--track"], null], ["a Run that chose the inbox", [], "inbox"]])(
      "wakes it for a message followed in its new Session with %s", async (_how, flags, delivery) => {
        const c = await command(["worker", ...flags, "--json", "hello"], { listed, delivery });
        expect(c.failures).toEqual([]);
        expect(c.wakes.map((request) => request.body.message)).toEqual([{ kind: "follows" }]);
        expect(c.sendTracked).toHaveBeenLastCalledWith("session-new", "hello",
          expect.objectContaining({ workspace: "workspace-new", messageTitle: HEADER }), expect.anything());
        expect(JSON.parse(c.printed)).toMatchObject({ target: { sessionId: "session-new" },
          receipt: { kind: "durable_message" } });
        expect(c.notes).toContain("worker was resting; Dure woke it for this message.");
      });

    it("says until when its account is at its limit, and sends nothing", async () => {
      const limitResetsAtMs = Date.UTC(2030, 0, 5, 14, 30);
      const f = restingBackend({ [WAKE]: new BackendTransportError("backend_transport_remote_error", { details: {
        code: "agent_runtime_wake_at_limit", disposition: "terminal", limitResetsAtMs } }) });
      for (const flags of [[], ["--track"]]) {
        const c = await command(["worker", ...flags, "--json", "hello"], { listed, f });
        expect(c.failures).toEqual([`${name} rests, and its account is at its usage limit until ` +
          `${limitResetTime(limitResetsAtMs)}. Nothing was sent. Send again then, or wake it now: ${wakeCommand}`]);
        expect(JSON.parse(c.printed).error).toMatchObject({ code: "dure_send_target_unavailable",
          deliveryState: "not_sent", cause: { remoteCode: "agent_runtime_wake_at_limit", limitResetsAtMs } });
      }
    });

    it.each([
      ["its backend is too old to wake it for a message",
        new BackendTransportError("backend_transport_profile_capability_missing"), []],
      ["no message reaches its provider as it starts", refusal("agent_runtime_wake_not_by_message"), []],
      ["the text is a provider command", undefined, ["/compact"]],
      ["it is a draft", undefined, ["--no-enter", "hello"]],
    ])("names the wake and sends nothing when %s", async (_why, answer, words) => {
      const f = restingBackend(answer ? { [WAKE]: answer } : {});
      const c = await command(["worker", ...(words.length ? words : ["hello"])], { listed, f });
      expect(c.failures).toHaveLength(1);
      expect(c.failures[0]).toContain("Nothing was sent.");
      expect(c.failures[0]).toContain(`Wake it with ${wakeCommand}, then send again.`);
      expect(c.wakes).toHaveLength(answer ? 1 : 0);
      expect(c.printed).toBe("");
    });

    it("says why when the wake fails", async () => {
      const f = restingBackend({ [WAKE]: refusal("agent_runtime_repair_required") });
      const c = await command(["worker", "--json", "hello"], { listed, f });
      expect(c.failures).toEqual([`${name} was resting, and its backend did not wake it ` +
        `(agent_runtime_repair_required). Nothing was sent. Wake it with ${wakeCommand}, then send again.`]);
      expect(JSON.parse(c.printed).error.deliveryState).toBe("not_sent");
    });

    it.each([
      ["may have the message", [], "outcome_unknown", "It may have the message. Check it with dure runtime get agent-term " +
        "--backend local and dure read before you send again."],
      ["has no followed message", ["--track"], "not_sent",
        "Nothing was sent. Check it with dure runtime get agent-term --backend local, then send again."],
    ])("says the agent %s when the wake's answer is lost", async (_what, flags, deliveryState, tail) => {
      const c = await command(["worker", ...flags, "--json", "hello"], { listed, f: restingBackend({ [WAKE]: lost }) });
      expect(c.failures).toEqual([`Dure could not confirm whether the backend woke ${name} (backend_transport_timeout). ${tail}`]);
      expect(JSON.parse(c.printed).error.deliveryState).toBe(deliveryState);
      expect(c.wakes).toHaveLength(1);
    });
  });

describe("dure send to a resting terminal agent that ends right after its start", () => {
  // The backend answers without a refusal only once it gave the message.
  it.each([["may have a given message", [], "outcome_unknown", "It may have the message."],
    ["has no followed message", ["--track"], "not_sent", "Nothing was sent."]])(
    "says that it %s", async (_what, flags, deliveryState, said) => {
      const ended = runtimeOf("agent-term", { state: "closed" });
      const c = await command(["worker", ...flags, "--json", "hello"], { f: restingBackend({ [WAKE]: ended }) });
      expect(c.failures).toHaveLength(1);
      expect(c.failures[0]).toContain("(closed:stopped)");
      expect(c.failures[0]).toContain(said);
      expect(JSON.parse(c.printed).error.deliveryState).toBe(deliveryState);
      expect(c.sendTracked).not.toHaveBeenCalled();
    });
});

describe("dure send when the backend refused after a start", () => {
  it.each(["agent_runtime_wake_outcome_unknown", "backend_request_worker_failed", "backend_request_deadline_exceeded"])(
    "does not say that nothing was sent for %s", async (code) => {
      const c = await command(["worker", "--json", "hello"], { f: restingBackend({ [WAKE]: refusal(code) }) });
      expect(c.failures[0]).toContain(`(${code}). It may have the message.`);
      expect(JSON.parse(c.printed).error.deliveryState).toBe("outcome_unknown");
    });

  it("names the send without --track for an agent without an inbox", async () => {
    const f = restingBackend({ [WAKE]: refusal("agent_runtime_wake_without_inbox") });
    const c = await command(["worker", "--track", "hello"], { f });
    expect(c.wakes.map(({ body }) => body.message)).toEqual([{ kind: "follows" }]);
    expect(c.failures).toEqual(["worker rests, and it has no inbox for a message to follow. Nothing was sent. " +
      "Send without --track, which wakes it."]);
  });

  it("wakes one named with its workspace", async () => {
    const c = await command(["worker", "--workspace", "workspace-new", "hello"]);
    expect(c.failures).toEqual([]);
    expect(c.wakes).toHaveLength(1);
  });
});

describe("dure send to a terminal agent that no message wakes", () => {
  it.each([["ended", { state: "closed" }], ["restarting by itself", { ...resting, state: "restarting" }]])(
    "asks for no wake of one that is %s", async (_how, state) => {
      for (const listed of [true, false]) {
        const f = sendBackend({ agents: { "agent-term": state }, runs: [runOf({ agentId: "agent-term", name: "worker" })] });
        const c = await command(["worker", "hello"], { listed, f });
        expect(c.failures).toHaveLength(1);
        expect(c.failures[0]).toContain("Nothing was sent.");
        expect(c.wakes).toEqual([]);
      }
    });

  it("says that it runs but did not take the message", async () => {
    let woken = false;
    const f = restingBackend({ "agent_runtime.projection.inspect": () => runtimeOf("agent-term",
      woken ? { ...resting, state: undefined } : resting) });
    const request = f.requestBackend;
    f.requestBackend = async (profile, asked) => {
      if (asked.operation !== WAKE) return request(profile, asked);
      woken = true;
      throw refusal("agent_inbox_silent");
    };
    const c = await command(["worker", "hello"], { f });
    expect(c.failures).toEqual(["worker runs now, but did not take the message (agent_inbox_silent). " +
      "Nothing was sent. Send it again."]);
  });
});

it("names the exact first prompt to follow only for the send the Host held", async () => {
  const awake = runtimeOf("agent-term", { ...resting, state: "stable" });
  awake.receipt.authority.authority.terminalEpoch = "start-1";
  const f = restingBackend({ [WAKE]: { ...awake, firstPrompt: { state: "held" } } });
  f.backend.profile.expected.capabilities.push("agent_spawn.first_prompt.v1");
  const c = await command(["worker", "hello"], { f });
  expect(c.printed).toContain("holds");
  expect(c.printed).toContain("dure wait session-new --workspace workspace-new --first-prompt start-1 --backend local");
  const json = await command(["worker", "--json", "hello"], { f });
  expect(JSON.parse(json.printed)).toMatchObject({
    receipt: { kind: "resting_agent", delivery: "sent" }, firstPrompt: { state: "held" },
  });
  expect(json.printed).not.toContain("hello");
});

it("ends --track when a worker without an inbox gets its held first prompt", async () => {
  const awake = runtimeOf("agent-term", { ...resting, state: "stable" });
  awake.receipt.authority.authority.terminalEpoch = "terminal-1";
  let slow = true;
  const f = restingBackend({ [WAKE]: ({body}) => body.message.kind === "follows"
    ? refusal("agent_runtime_wake_first_prompt_only") : { ...awake, firstPrompt: { state: "held" } },
    "sessions.show": () => {
      if (slow) { slow = false; throw lost; }
      return { schemaVersion: 1, session: { ...sessionRow("session-new", "workspace-new"),
      agentRuntimeState: { terminal_epoch: "terminal-1", revision: "2", observed_through_output_seq: "12",
        lifecycle: "running", activity: "working", attention: "none", attention_id: null,
        source: "provider_event", turn_completed_count: "0", fresh_prompt: { state: "written" } } } };
    },
  });
  f.backend.profile.expected.capabilities.push("agent_spawn.first_prompt.v1");
  const c = await command(["worker", "--track", "--json", "hello"], { f });
  expect(c.failures).toEqual([]);
  expect(JSON.parse(c.printed).firstPrompt).toEqual({ state: "written" });
  expect(c.wakes.map(({body}) => body.message.kind)).toEqual(["follows", "given"]);
  expect(c.sendTracked).not.toHaveBeenCalled();
});

it("reports an immediate write for --track on a terminal without an inbox", async () => {
  const awake = runtimeOf("agent-term", { ...resting, state: "stable" });
  const f = restingBackend({ [WAKE]: ({ body }) => body.message.kind === "follows"
    ? refusal("agent_runtime_wake_first_prompt_only") : { ...awake, firstPrompt: { state: "written" } } });
  f.backend.profile.expected.capabilities.push("agent_spawn.first_prompt.v1");
  const c = await command(["worker", "--track", "--json", "hello"], { f });
  expect(JSON.parse(c.printed)).toMatchObject({ ok: true, firstPrompt: { state: "written" } });
  expect(c.wakes.map(({ body }) => body.message.kind)).toEqual(["follows", "given"]);
});

it("never reports successful tracking without the promised answer", async () => {
  const awake = runtimeOf("agent-term", { ...resting, state: "stable" });
  const f = restingBackend({ [WAKE]: ({ body }) => body.message.kind === "follows"
    ? refusal("agent_runtime_wake_first_prompt_only") : awake });
  f.backend.profile.expected.capabilities.push("agent_spawn.first_prompt.v1");
  const c = await command(["worker", "--track", "hello"], { f });
  expect(c.failures).toHaveLength(1);
});

it("never bypasses a Run's inbox choice to follow a held first prompt", async () => {
  const f = restingBackend({ [WAKE]: refusal("agent_runtime_wake_first_prompt_only"),
    "agent_spawn.list": { schemaVersion: 1, nextCursor: null, runs: [
      runOf({ agentId: "agent-term", name: "worker", workspaceId: "workspace-new", sendDelivery: "inbox" }),
    ] },
  });
  f.backend.profile.expected.capabilities.push("agent_spawn.first_prompt.v1");
  const c = await command(["worker", "--track", "hello"], { f });
  expect(c.wakes.map(({body}) => body.message.kind)).toEqual(["follows"]);
  expect(c.failures).toHaveLength(1);
});

it("ends --track on a first prompt loss during the wake", async () => {
  const awake = runtimeOf("agent-term", { ...resting, state: "stable" });
  const firstPrompt = { state: "let_go", reason: "person_prompt" };
  const f = restingBackend({ [WAKE]: ({ body }) => body.message.kind === "follows"
    ? refusal("agent_runtime_wake_first_prompt_only") : { ...awake, firstPrompt } });
  f.backend.profile.expected.capabilities.push("agent_spawn.first_prompt.v1");
  const before = process.exitCode;
  try {
    const c = await command(["worker", "--track", "--json", "hello"], { f });
    const report = JSON.parse(c.printed);
    expect(report).toMatchObject({ ok: false, firstPrompt, receipt: { delivery: "sent" } });
    expect(report.diagnostic.message).toContain("dure send agent-term --file");
    expect(process.exitCode).toBe(1);
  } finally {
    process.exitCode = before;
  }
});

it("puts inbox tracking first and gives one follow-up for a held message in send help", async () => {
  const { printed } = await command(["--help"]);
  expect(printed).toMatch(/--track +Send through the inbox or Chat/);
  expect(printed).toContain("follow the printed dure wait command");
  expect(printed).not.toContain("let_go");
});

it("keeps a held send accepted when --track times out", async () => {
  const awake = runtimeOf("agent-term", { ...resting, state: "stable" });
  awake.receipt.authority.authority.terminalEpoch = "terminal-1";
  const f = restingBackend({ [WAKE]: ({ body }) => body.message.kind === "follows"
    ? refusal("agent_runtime_wake_first_prompt_only") : { ...awake, firstPrompt: { state: "held" } },
    "sessions.show": () => { throw lost; },
  });
  f.backend.profile.expected.capabilities.push("agent_spawn.first_prompt.v1");
  const before = process.exitCode;
  try {
    let elapsed = 0;
    vi.spyOn(performance, "now").mockImplementation(() => (elapsed += 90_000_000));
    const c = await command(["worker", "--track", "--json", "hello"], { f });
    expect(process.exitCode).toBe(124);
    expect(JSON.parse(c.printed)).toMatchObject({ ok: true, firstPrompt: { state: "held" } });
    expect(c.wakes.map(({ body }) => body.message.kind)).toEqual(["follows", "given"]);
  } finally {
    process.exitCode = before;
  }
});

it("ends tracking when the Host exited without an agent state", async () => {
  const awake = runtimeOf("agent-term", { ...resting, state: "stable" });
  awake.receipt.authority.authority.terminalEpoch = "terminal-1";
  const f = restingBackend({ [WAKE]: ({ body }) => body.message.kind === "follows"
    ? refusal("agent_runtime_wake_first_prompt_only") : { ...awake, firstPrompt: { state: "held" } },
    "sessions.show": () => ({ schemaVersion: 1, session: { ...sessionRow("session-new", "workspace-new"),
      lifecycle: "exited", health: "exited", agentRuntimeState: null } }),
  });
  f.backend.profile.expected.capabilities.push("agent_spawn.first_prompt.v1");
  const before = process.exitCode;
  try {
    let elapsed = 0;
    vi.spyOn(performance, "now").mockImplementation(() => (elapsed += 90_000_000));
    const c = await command(["worker", "--track", "--json", "hello"], { f });
    expect(process.exitCode).toBe(2);
    expect(JSON.parse(c.printed)).toMatchObject({ ok: false, firstPrompt: { state: "unknown" } });
  } finally {
    process.exitCode = before;
  }
});

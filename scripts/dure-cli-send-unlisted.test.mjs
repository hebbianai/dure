import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { configuredBackendProfileIds } from "../cli/lib/backend-query-context.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { LocalBackendError } from "../cli/lib/local-backend-error.mjs";
import { readMessageTracking } from "../cli/lib/tracked-message.mjs";
import { parseOpts } from "../cli/lib/cli-options.mjs";
import { CLIENT_OUTBOX_CAPABILITY } from "../cli/lib/client-outbox-send.mjs";
import { runSendCommand } from "../cli/lib/send-command.mjs";
import { findUnlistedTarget, sendThroughBackend } from "../cli/lib/send-unlisted-target.mjs";
import { localEndpoint } from "./lib/dure-cli-local-backend-fixture.mjs";
import {
  SHOW, SLEEP, appendTimelineRow, binding, refusal, runOf, runtimeOf, sendBackend, sessionRow,
} from "./fixtures/send-backend.mjs";

const homes = [];
afterEach(() => {
  vi.restoreAllMocks();
  for (const home of homes.splice(0)) fs.rmSync(home, { recursive: true, force: true });
});

/** A DURE_HOME of its own, where a tracked send keeps its tracking file. */
function scratchHome() {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "dure-send-track-"));
  homes.push(home);
  return { DURE_HOME: home };
}

const terminal = (name, projectId = "qa") => ({ interactionProfile: "native_cli", projectId,
  sessionId: `session-${name}`, workspaceId: `workspace-${name}` });

/** A backend without the app: `worker` (agent-term) runs in a terminal and
 * `chatty` (agent-chat) in Chat, each started by a Run. */
function headless({ agents = {}, runs = [], ...rest } = {}) {
  return sendBackend({
    agents: { "agent-term": terminal("term"), ...agents },
    runs: [runOf({ agentId: "agent-term", name: "worker", workspaceId: "workspace-term" }),
      runOf({ agentId: "agent-chat", name: "chatty" }), ...runs],
    ...rest,
  });
}

/** findUnlistedTarget, then sendThroughBackend, as dure send runs them,
 * with a recording exact-Session writer. A refusal is its sentence, and
 * `failure` the SendFailure that states it. */
async function unlisted(target, args = [], f = headless(), environment = {}, text = "hello") {
  const sendExactSession = vi.fn(async (sessionId, _text, opts) =>
    ({ sessionId, workspaceId: opts.workspace, receipt: { atomic: true } }));
  const opts = parseOpts([...args, "hello"]);
  const scope = { backend: f.backend, requestBackend: f.requestBackend };
  const found = await findUnlistedTarget(target, opts, { ...scope, environment });
  if (found.refusal) return { refusal: found.refusal.message, failure: found.refusal, sendExactSession, f };
  const sent = await sendThroughBackend(found.agent, text, opts, { ...scope, sendExactSession });
  return { ...sent, refusal: sent.refusal?.message, failure: sent.refusal, sendExactSession, f };
}

const termWrite = ["session-term", "hello", expect.objectContaining({ workspace: "workspace-term" })];

/** `worker` in projects qa (agent-term) and web (agent-web), which the
 * backend's project records name "checks" and "site", and `chatty` in qa. */
function twoProjects({ agents = {}, runs = [], projects = { qa: "checks", web: "site" }, ...rest } = {}) {
  return headless({
    agents: { "agent-web": terminal("web", "web"), ...agents },
    runs: [runOf({ agentId: "agent-web", name: "worker", projectId: "web", workspaceId: "workspace-web" }), ...runs],
    projects, ...rest,
  });
}

/** `chatty` (agent-chat), a Chat agent whose runtime hibernated at SLEEP. */
const dormantChat = () => ({ interactionProfile: "structured_protocol", state: "dormant" });
const WAKE = "agent_runtime.wake";
const wakeChatty = "dure runtime wake agent-chat --operation-id sleep-1 --expected-revision 2 --backend local";

/** A dormant chatty whose wake answers `answer` (a runtime, or an Error to
 * throw), after which its runtime reads as `after`. */
function wakeLeaves(answer, after) {
  let woken = false;
  return headless({ agents: { "agent-chat": dormantChat() }, answers: {
    [WAKE]: () => { woken = true; return answer; },
    "agent_runtime.projection.inspect": ({ body: { agentId } }) => (agentId !== "agent-chat" ? runtimeOf(agentId)
      : woken ? after : runtimeOf(agentId, dormantChat())),
  } });
}
const asleep = runtimeOf("agent-chat", dormantChat());

describe("dure send to an Agent that only its backend names", () => {
  it.each([["its Run name", "worker"], ["its Agent ID", "agent-term"], ["its Run operation ID", "op-agent-term"]])(
    "writes to a terminal Agent named by %s in the Session its backend runs it in now", async (_case, target) => {
      const { agent, sendExactSession, f } = await unlisted(target);
      expect(agent).toEqual({ id: "agent-term", name: "worker",
        runtimeBinding: { sessionId: "session-term", workspaceId: "workspace-term" } });
      expect(sendExactSession).toHaveBeenCalledTimes(1);
      expect(sendExactSession).toHaveBeenCalledWith(...termWrite);
      expect(f.writes()).toEqual([]);
    });

  it.each([["its Run name", "chatty"], ["its Agent ID", "agent-chat"]])(
    "sends to a Chat agent named by %s through its conversation", async (_case, target) => {
      const { agent, input, sendExactSession, f } = await unlisted(target);
      expect(agent).toEqual({ id: "agent-chat", name: "chatty", chat: true });
      expect(input.receipt).toEqual({ kind: "structured_chat", delivery: "sent",
        inputId: f.writes()[0].body.clientMessageId });
      expect(sendExactSession).not.toHaveBeenCalled();
      expect(f.writes()).toHaveLength(1);
    });

  it("reaches an Agent the app started, which has no Run record, by its Agent ID", async () => {
    const { agent, sendExactSession } = await unlisted("agent-app", [], headless({ agents: { "agent-app": terminal("app") } }));
    expect(agent).toMatchObject({ id: "agent-app", name: "agent-app" });
    expect(sendExactSession).toHaveBeenCalledWith("session-app", "hello", expect.objectContaining({ workspace: "workspace-app" }));
  });

  it("sends nothing to an Agent that is restarting, and says to try again in a few seconds", async () => {
    const restarting = { interactionProfile: "native_cli", state: "restarting" };
    const { refusal: refused, sendExactSession, f } = await unlisted("worker", [],
      headless({ agents: { "agent-term": restarting } }));
    expect(refused).toBe("worker has no running chat or terminal on this backend (transitioning:source_stopped). " +
      "Nothing was sent. This Agent is restarting (operation sleep-1) and goes on by itself. " +
      "Try again in a few seconds; dure runtime get agent-term shows when it runs.");
    expect(sendExactSession).not.toHaveBeenCalled();
    expect(f.writes()).toEqual([]);
  });

  it("writes to a Session bound to a terminal Agent, which is the Session it runs in", async () => {
    const { agent, sendExactSession } = await unlisted("session-term", [], headless({ owners: { "session-term": ["agent-term"] } }));
    expect(agent.id).toBe("agent-term");
    expect(sendExactSession).toHaveBeenCalledWith(...termWrite);
  });

  it.each([
    ["closed", { state: "closed" }, "closed:stopped"],
    ["never started", undefined, "unmanaged"],
  ])("sends nothing to an Agent whose runtime is %s", async (_case, runtime, state) => {
    const { refusal: refused, sendExactSession, f } = await unlisted("worker", [], headless({ agents: { "agent-term": runtime } }));
    expect(refused).toBe(`worker has no running chat or terminal on this backend (${state}). Nothing was sent. ` +
      "See it with dure runs show agent-term.");
    expect(sendExactSession).not.toHaveBeenCalled();
    expect(f.writes()).toEqual([]);
  });
});

describe("dure send to a Chat agent whose runtime is dormant", () => {
  it.each([["its Run name", "chatty"], ["its Agent ID", "agent-chat"]])(
    "wakes one named by %s through its backend's runtime wake, then sends once", async (_case, target) => {
      const f = headless({ agents: { "agent-chat": dormantChat() } });
      const { agent, input, sendExactSession } = await unlisted(target, [], f);
      expect(agent).toEqual({ id: "agent-chat", name: "chatty", chat: true,
        dormant: { operationId: SLEEP.operationId, expectedJournalRevision: SLEEP.journalRevision } });
      expect(input.receipt).toEqual({ kind: "structured_chat", delivery: "sent", woke: true,
        inputId: f.writes()[0].body.clientMessageId });
      const wakes = f.requests.filter((request) => request.operation === WAKE);
      expect(wakes).toMatchObject([{ requiredCapabilities: [WAKE], body: { schemaVersion: 1, agentId: "agent-chat",
        operationId: SLEEP.operationId, expectedJournalRevision: SLEEP.journalRevision } }]);
      // The conversation is read and written only once the backend has woken it.
      const operations = f.operations();
      expect(operations.indexOf(WAKE)).toBeLessThan(operations.findIndex((op) => op.startsWith("agent_conversation.")));
      expect(f.writes()).toMatchObject([{ operation: "agent_conversation.start_turn", body: { input: "hello" } }]);
      expect(sendExactSession).not.toHaveBeenCalled();
    });

  it("wakes nothing for a provider command that its Chat would not run", async () => {
    const f = headless({ agents: { "agent-chat": dormantChat() }, answers: {
      "agent_conversation.inspect": { schemaVersion: 1, binding: { ...binding, providerId: "codex" } } } });
    const { refusal: refused, failure } = await unlisted("chatty", [], f, {}, "/compact");
    expect(failure).toMatchObject({ code: "dure_send_target_unavailable", deliveryState: "not_sent" });
    expect(refused).toContain("agent-chat runs in a codex Chat, which has no provider commands");
    expect(f.operations()).not.toContain(WAKE);
    expect(f.writes()).toEqual([]);
  });

  it("wakes nothing again and delivers nothing twice for a repeated send with the same key", async () => {
    const f = headless({ agents: { "agent-chat": dormantChat() } });
    await unlisted("chatty", ["--idempotency-key", "key-1"], f);
    const again = await unlisted("chatty", ["--idempotency-key", "key-1"], f);
    expect(again.input.receipt).toEqual({ kind: "structured_chat", delivery: "sent", inputId: f.writes()[0].body.clientMessageId });
    expect(f.operations().filter((op) => op === WAKE)).toHaveLength(1);
    expect(f.writes()).toHaveLength(1);
  });

  it("sends once, without saying it woke it, when another sender woke it first and this wake was refused", async () => {
    const f = wakeLeaves(refusal("agent_runtime_transition_conflict"),
      runtimeOf("agent-chat", { interactionProfile: "structured_protocol" }));
    const { input, refusal: refused } = await unlisted("chatty", [], f);
    expect(refused).toBeUndefined();
    expect(input.receipt).toEqual({ kind: "structured_chat", delivery: "sent", inputId: f.writes()[0].body.clientMessageId });
    expect(f.writes()).toHaveLength(1);
  });

  const starting = { ...asleep, stage: "target_starting", deferredTarget: { state: "requested" }, journalRevision: 3 };
  const unrepaired = { ...asleep, stage: "repair_required", journalRevision: 4 };
  it.each([
    ["refuses it and it stays dormant", refusal("recovering"), asleep,
      `(recovering). Nothing was sent. Wake it with ${wakeChatty}, then send again.`],
    ["answers with a runtime still starting", starting, starting,
      "(transitioning:target_starting). Nothing was sent. This Agent is restarting (operation sleep-1) and goes " +
      "on by itself. Try again in a few seconds; dure runtime get agent-chat shows when it runs."],
    ["fails to start its provider", refusal("agent_runtime_repair_required"), unrepaired,
      "(agent_runtime_repair_required). Nothing was sent. A runtime change, such as an account switch, did not start " +
      "its provider (operation sleep-1), so nothing is running. Preview restarting this Agent as it was before that " +
      "change with dure runs resume agent-chat."],
    ["refuses it because it was stopped meanwhile", refusal("agent_runtime_transition_conflict"),
      runtimeOf("agent-chat", { state: "closed" }),
      "(agent_runtime_transition_conflict). Nothing was sent. See it with dure runs show agent-chat."],
  ])("sends nothing when its backend %s, and names why and what to do next", async (_case, answer, after, tail) => {
    const f = wakeLeaves(answer, after);
    const { refusal: refused } = await unlisted("chatty", [], f);
    expect(refused).toBe(`chatty was not running, and its backend did not wake it ${tail}`);
    expect(f.writes()).toEqual([]);
  });

  it("sends nothing when the wake's answer is lost, and does not say it was not woken", async () => {
    const f = wakeLeaves(new BackendTransportError("backend_transport_timeout"), asleep);
    const { refusal: refused } = await unlisted("chatty", [], f);
    expect(refused).toBe("Dure could not confirm whether the backend woke chatty (backend_transport_timeout). " +
      "Nothing was sent. Check it with dure runtime get agent-chat --backend local, then send again.");
    expect(f.writes()).toEqual([]);
  });

  it("sends once when a wake whose answer was lost woke it after all", async () => {
    const f = wakeLeaves(new BackendTransportError("backend_transport_timeout"),
      runtimeOf("agent-chat", { interactionProfile: "structured_protocol" }));
    const { input } = await unlisted("chatty", [], f);
    expect(input.receipt).toEqual({ kind: "structured_chat", delivery: "sent", inputId: f.writes()[0].body.clientMessageId });
    expect(f.writes()).toHaveLength(1);
  });

  it.each([["--no-enter"], ["--window-label", "main"]])("wakes nothing for %s, which it refuses", async (...flag) => {
    const f = headless({ agents: { "agent-chat": dormantChat() } });
    const { refusal: refused } = await unlisted("chatty", flag, f);
    expect(refused).toContain("Nothing was sent.");
    expect(f.operations()).not.toContain(WAKE);
  });

  it.each([
    ["a stopped Chat agent", "chatty", { "agent-chat": { state: "closed" } },
      "chatty has no running chat or terminal on this backend (closed:stopped). Nothing was sent. " +
      "See it with dure runs show agent-chat."],
  ])("still refuses %s and wakes nothing", async (_case, target, agents, message) => {
    const f = headless({ agents });
    const { refusal: refused, sendExactSession } = await unlisted(target, [], f);
    expect(refused).toBe(message);
    expect(f.operations()).not.toContain(WAKE);
    expect(sendExactSession).not.toHaveBeenCalled();
    expect(f.writes()).toEqual([]);
  });
});

describe("a name that Runs in several projects share", () => {
  /** `worker` in projects qa (agent-term) and web (agent-web), and the
   * sender agent-lead in `callerProject`, bound to Session session-lead. */
  const shared = (callerProject) => headless({
    agents: { "agent-web": terminal("web", "web"), "agent-lead": terminal("lead", callerProject) },
    runs: [runOf({ agentId: "agent-web", name: "worker", projectId: "web", workspaceId: "workspace-web" })],
    owners: { "session-lead": ["agent-lead"] },
  });
  const inLeadSession = { HMUX_SESSION_ID: "session-lead", HMUX_WORKSPACE_ID: "workspace-lead" };

  it.each([
    ["its terminal's Session", inLeadSession],
    ["the Agent its Chat runtime names", { DURE_AGENT_ID: "agent-lead" }],
  ])("selects the one in the sender's own project, found by %s", async (_case, environment) => {
    const { agent, sendExactSession } = await unlisted("worker", [], shared("web"), environment);
    expect(agent.id).toBe("agent-web");
    expect(sendExactSession).toHaveBeenCalledWith("session-web", "hello", expect.objectContaining({ workspace: "workspace-web" }));
  });

  it.each([
    ["no sender Agent", shared("web"), {}],
    ["a sender in a third project", shared("ops"), inLeadSession],
  ])("lists the candidates and sends nothing for %s", async (_case, f, environment) => {
    const { refusal: refused, sendExactSession } = await unlisted("worker", [], f, environment);
    expect(refused.split("\n")).toEqual([
      "2 Runs match worker. Retry with one of them:",
      "  worker\tqa\tstable", "    dure send agent-term",
      "  worker\tweb\tstable", "    dure send agent-web",
      "Nothing was sent.",
    ]);
    expect(sendExactSession).not.toHaveBeenCalled();
  });

  it.each([
    ["the same project", "qa"],
    ["the sender's project, while the one that runs is in another", "web"],
  ])("selects the one Agent that exists now over a closed one in %s", async (_case, runningProject) => {
    const f = headless({
      agents: { "agent-term": { state: "closed" }, "agent-new": terminal("new", runningProject) },
      runs: [runOf({ agentId: "agent-new", name: "worker", projectId: runningProject })],
      owners: { "session-lead": ["agent-lead"] },
    });
    const { agent, sendExactSession } = await unlisted("worker", [], f, inLeadSession);
    expect(agent.id).toBe("agent-new");
    expect(sendExactSession).toHaveBeenCalledWith("session-new", "hello", expect.objectContaining({ workspace: "workspace-new" }));
  });

  it("lists every Run, with how each runs, when none of them runs now", async () => {
    const f = headless({ agents: { "agent-term": { state: "closed" } },
      runs: [runOf({ agentId: "agent-web", name: "worker", projectId: "web" })] });
    const { refusal: refused } = await unlisted("worker", [], f);
    expect(refused).toContain("  worker\tqa\tclosed:stopped\n    dure send agent-term\n");
    expect(refused).toContain("  worker\tweb\tunmanaged\n    dure send agent-web\n");
  });

  it("selects the Agent that runs now however many earlier Runs share its name, reading 8 at a time", async () => {
    const older = Array.from({ length: 20 }, (_, i) => `agent-lane-old-${i}`);
    const f = headless({
      agents: { "agent-lane": terminal("lane"), ...Object.fromEntries(older.map((id) => [id, { state: "closed" }])) },
      runs: ["agent-lane", ...older].map((agentId) => runOf({ agentId, name: "lane" })),
    });
    let reading = 0;
    let most = 0;
    const { requestBackend } = f;
    f.requestBackend = async (profile, request) => {
      const inspects = request.operation === "agent_runtime.projection.inspect";
      if (inspects) most = Math.max(most, reading += 1);
      await new Promise((resolve) => setImmediate(resolve));
      if (inspects) reading -= 1;
      return requestBackend(profile, request);
    };
    const { agent, sendExactSession } = await unlisted("lane", [], f);
    expect(agent.id).toBe("agent-lane");
    expect(sendExactSession).toHaveBeenCalledTimes(1);
    expect(most).toBe(8);
  });

  // agent-term was moved to another account, so its Session is not the one its
  // Run started; the others' programs ended while their views stay `stable`.
  const moved = (options = {}) => headless({ agents: { "agent-term": { ...terminal("term"), sessionId: "runtime-native-moved" },
    "agent-old": terminal("old"), "agent-older": terminal("older") },
  runs: ["agent-old", "agent-older"].map((agentId) => runOf({ agentId, name: "worker" })),
  gone: ["session-old", "session-older"], ...options });

  it.each(["worker", "qa-app/worker"])("selects the Agent whose Session is alive over ended ones the backend still binds, by %s", async (target) => {
    const f = moved({ projects: { qa: "qa-app" } });
    const { agent, sendExactSession } = await unlisted(target, [], f);
    expect(agent.id).toBe("agent-term");
    expect(sendExactSession).toHaveBeenCalledWith("runtime-native-moved", "hello", expect.anything());
    expect(f.operations().filter((operation) => operation === "sessions.list")).toHaveLength(1);
  });

  it.each([["its Host takes no connection", (rows) => rows.map((row) => ({ ...row, ...(row.session_id === "runtime-native-moved" ? {} : { health: "stale_transport" }) }))],
    ["it is no longer listed", (rows) => rows.filter((row) => row.session_id === "runtime-native-moved")]])(
    "selects the Agent shown running over one of whose Session %s", async (_case, answer) => {
      const f = moved({ gone: [], answers: { "sessions.list": ({ body: { prioritized } }) => ({ schemaVersion: 1, complete: true,
        sessions: answer(prioritized.map(({ sessionId, workspaceId }) => sessionRow(sessionId, workspaceId))) }) } });
      expect((await unlisted("worker", [], f)).agent.id).toBe("agent-term");
    });

  it("names only the Agents that run when several do", async () => {
    const { refusal: refused, sendExactSession } = await unlisted("worker", [], moved({ gone: ["session-older"] }));
    expect(refused.split("\n")).toEqual(["2 Runs match worker. Retry with one of them:",
      "  worker\tqa\tstable", "    dure send agent-old", "  worker\tqa\tstable", "    dure send agent-term", "Nothing was sent."]);
    expect(sendExactSession).not.toHaveBeenCalled();
  });

  it("says how each stands when none runs", async () => {
    const { refusal: refused } = await unlisted("worker", [],
      moved({ gone: ["session-old", "session-older", "runtime-native-moved"] }));
    expect(refused).toContain("3 Runs match worker.");
    expect(refused.match(/\texited\n/g)).toHaveLength(3);
  });

  it.each([
    ["the Sessions can't be listed", refusal("hmux_session_query_failed")],
    ["a Host did not answer in time", ({ body: { prioritized } }) => ({ schemaVersion: 1, complete: true,
      sessions: prioritized.map(({ sessionId, workspaceId }) => ({ ...sessionRow(sessionId, workspaceId), health: "unprobed" })) })],
  ])("counts every one as running while %s", async (_case, answer) => {
    const { refusal: refused, sendExactSession } = await unlisted("worker", [], moved({ answers: { "sessions.list": answer } }));
    expect(refused).toContain("3 Runs match worker.");
    expect(sendExactSession).not.toHaveBeenCalled();
  });

  it("leaves out a change that did not start its provider, and keeps a dormant Agent", async () => {
    const parked = (state) => moved({ answers: { "agent_runtime.projection.inspect": ({ body: { agentId } }) =>
      agentId !== "agent-old" ? runtimeOf(agentId, agentId === "agent-term" ? terminal("term") : { state: "closed" })
        : state === "dormant" ? runtimeOf(agentId, { ...terminal("old"), state })
          : { ...runtimeOf(agentId, { ...terminal("old"), state: "dormant" }), stage: "repair_required", deferredTarget: undefined } } });
    expect((await unlisted("worker", [], parked("repair_required"))).agent.id).toBe("agent-term");
    expect((await unlisted("worker", [], parked("dormant"))).refusal).toContain("2 Runs match worker.");
  });

  it("selects none of them while one of their runtimes cannot be read", async () => {
    // agent-term (worker in qa, the sender's project) cannot be read.
    const running = { "agent-web": terminal("web", "web"), "agent-lead": terminal("lead", "qa") };
    const unreadable = headless({ agents: running,
      runs: [runOf({ agentId: "agent-web", name: "worker", projectId: "web", workspaceId: "workspace-web" })],
      owners: { "session-lead": ["agent-lead"] },
      answers: { "agent_runtime.projection.inspect": (request) => (request.body.agentId === "agent-term"
        ? new BackendTransportError("backend_transport_timeout") : runtimeOf(request.body.agentId, running[request.body.agentId])) } });
    const { refusal: refused, sendExactSession } = await unlisted("worker", [], unreadable, inLeadSession);
    expect(refused).toContain("2 Runs match worker.");
    expect(refused).toContain("  worker\tqa\tunavailable\n");
    expect(sendExactSession).not.toHaveBeenCalled();
  });

  it("compares the project each Agent is in now, not the one its Run started in", async () => {
    // agent-term started in qa and moved to web; the sender is in qa.
    const f = shared("qa");
    const moved = headless({ agents: { "agent-term": terminal("term", "web"), "agent-web": terminal("web", "web"),
      "agent-lead": terminal("lead", "qa") }, runs: [runOf({ agentId: "agent-web", name: "worker", projectId: "web",
      workspaceId: "workspace-web" })], owners: { "session-lead": ["agent-lead"] } });
    expect((await unlisted("worker", [], f, inLeadSession)).agent.id).toBe("agent-term");
    const { refusal: refused, sendExactSession } = await unlisted("worker", [], moved, inLeadSession);
    expect(refused).toContain("2 Runs match worker.");
    expect(sendExactSession).not.toHaveBeenCalled();
  });

  it("reads the sender's project only when a name is shared", async () => {
    const { f } = await unlisted("chatty", [], shared("web"), inLeadSession);
    expect(f.operations()).not.toContain("agent_runtime.native_session.resolve.v1");
  });
});

describe("project/name, by the name the backend's project records give the project", () => {
  it.each([["checks/worker", "agent-term", "session-term"], ["site/worker", "agent-web", "session-web"]])(
    "%s reaches the worker in that project, of two projects that each have one", async (target, id, session) => {
      const { agent, sendExactSession, f } = await unlisted(target, [], twoProjects());
      expect(agent).toMatchObject({ id, name: "worker", project: target.split("/")[0] });
      expect(sendExactSession).toHaveBeenCalledTimes(1);
      expect(sendExactSession).toHaveBeenCalledWith(session, "hello", expect.anything());
      expect(f.requests.find((request) => request.operation === "agent_spawn.list").body.selector).toBe("worker");
    });

  it("reaches a Chat agent by a name only its project has", async () => {
    const { agent, f } = await unlisted("checks/chatty", [], twoProjects());
    expect(agent).toEqual({ id: "agent-chat", name: "chatty", project: "checks", chat: true });
    expect(f.writes()).toHaveLength(1);
  });

  it.each([
    ["a project the backend does not name, such as a project ID", "qa/worker",
      "No project on backend local is named qa. List them with dure projects list --backend local."],
    ["a project with no Run of that name", "site/chatty", "No Agent named chatty is in project site on backend local."],
    ["a name no Run has", "site/nobody", "No Agent named nobody is in project site on backend local."],
  ])("sends nothing for %s", async (_case, target, message) => {
    const { refusal: refused, sendExactSession, f } = await unlisted(target, [], twoProjects());
    expect(refused).toBe(`${message} Nothing was sent.`);
    expect(sendExactSession).not.toHaveBeenCalled();
    expect(f.writes()).toEqual([]);
  });

  it("takes the project's name up to the last slash, since a Run name has none", async () => {
    const { agent } = await unlisted("team/site/worker", [], twoProjects({ projects: { qa: "checks", web: "team/site" } }));
    expect(agent).toMatchObject({ id: "agent-web", project: "team/site" });
  });

  it("follows the project an Agent is in now, not the one its Run started in", async () => {
    // agent-term started in qa and moved to web, where agent-web runs too.
    const moved = twoProjects({ agents: { "agent-term": terminal("term", "web") } });
    expect((await unlisted("checks/worker", [], moved)).refusal)
      .toBe("No Agent named worker is in project checks on backend local. Nothing was sent.");
    const { refusal: refused, sendExactSession } = await unlisted("site/worker", [], moved);
    expect(refused.split("\n")).toEqual([
      "2 Runs match site/worker. Retry with one of them:",
      "  worker\tsite\tstable", "    dure send agent-term",
      "  worker\tsite\tstable", "    dure send agent-web",
      "Nothing was sent.",
    ]);
    expect(sendExactSession).not.toHaveBeenCalled();
  });

  it("selects, of the Runs a project's name shares, the one Agent that exists now", async () => {
    const f = twoProjects({ agents: { "agent-old": { state: "closed" } },
      runs: [runOf({ agentId: "agent-old", name: "worker", projectId: "web" })] });
    const { agent, sendExactSession } = await unlisted("site/worker", [], f);
    expect(agent.id).toBe("agent-web");
    expect(sendExactSession).toHaveBeenCalledWith("session-web", "hello", expect.anything());
  });

  it("reads each Agent's runtime once while it places and then narrows the Runs", async () => {
    const f = twoProjects({ agents: { "agent-old": { state: "closed" } },
      runs: [runOf({ agentId: "agent-old", name: "worker", projectId: "web" })] });
    await unlisted("site/worker", [], f);
    const inspected = f.requests.filter((request) => request.operation === "agent_runtime.projection.inspect")
      .map((request) => request.body.agentId);
    // Three namesakes placed, then agent-web read again for where it takes input.
    expect(inspected.sort()).toEqual(["agent-old", "agent-term", "agent-web", "agent-web"]);
  });

  it("reads which project each of more than 8 Runs of the name is in now", async () => {
    // agent-term started in qa and moved to web, beside agent-web; 9 closed Runs started in qa.
    const closed = Array.from({ length: 9 }, (_, i) => `agent-closed-${i}`);
    const f = twoProjects({ agents: { "agent-term": terminal("term", "web"),
      ...Object.fromEntries(closed.map((id) => [id, { state: "closed" }])) },
    runs: closed.map((agentId) => runOf({ agentId, name: "worker", projectId: "qa" })) });
    const site = await unlisted("site/worker", [], f);
    expect(site.refusal).toMatch(/^2 Runs match site\/worker\. /);
    expect(site.refusal).toContain("dure send agent-term");
    expect(site.refusal).toContain("dure send agent-web");
    expect(site.refusal).not.toContain("agent-closed");
    const checks = await unlisted("checks/worker", [], f);
    expect(checks.refusal).toMatch(/^9 Runs match checks\/worker\. /);
    expect(checks.refusal).not.toContain("dure send agent-term");
    expect(checks.refusal).not.toContain("dure send agent-web");
    expect(site.sendExactSession).not.toHaveBeenCalled();
    expect(checks.sendExactSession).not.toHaveBeenCalled();
  });

  it("selects none, listing them, when more Runs share the name than one page holds", async () => {
    const older = Array.from({ length: 64 }, (_, i) => runOf({ agentId: `agent-old-${String(i).padStart(2, "0")}`,
      name: "worker", projectId: "qa" }));
    const f = twoProjects({ answers: { "agent_spawn.list": { schemaVersion: 1, runs: older, nextCursor: older.at(-1).operationId } } });
    const { refusal: refused } = await unlisted("site/worker", [], f);
    expect(refused.split("\n")[0])
      .toBe("More than 64 Runs are named worker, too many to read which are in project site now. Retry with one of them:");
  });

  it("selects none while it cannot read where one of the Runs is now", async () => {
    // agent-term (started in qa, maybe moved since) cannot be read; agent-web runs in web.
    const f = twoProjects({ answers: { "agent_runtime.projection.inspect": (request) => (request.body.agentId === "agent-term"
      ? new BackendTransportError("backend_transport_timeout") : runtimeOf(request.body.agentId, terminal("web", "web"))) } });
    const site = await unlisted("site/worker", [], f);
    expect(site.refusal.split("\n")).toEqual([
      "Where some Runs named worker are now cannot be read, so site/worker may select any of these. Retry with one of them:",
      "  worker\tweb\tstable", "    dure send agent-web",
      "  worker\tqa\tunavailable", "    dure send agent-term",
      "Nothing was sent.",
    ]);
    const checks = await unlisted("checks/worker", [], f);
    expect(checks.refusal).toContain("so checks/worker may select any of these. Retry with one of them:\n" +
      "  worker\tqa\tunavailable\n    dure send agent-term\nNothing was sent.");
    expect(site.sendExactSession).not.toHaveBeenCalled();
    expect(checks.sendExactSession).not.toHaveBeenCalled();
    // A bare name lists both, and names the one it placed without a command
    // that would refuse the same way.
    const bare = await unlisted("worker", [], f);
    expect(bare.refusal).toContain("  worker\tsite\tstable\n    dure send agent-web\n");
  });

  it("lists each candidate of a shared name with the project/name that selects it", async () => {
    const { refusal: refused } = await unlisted("worker", [], twoProjects());
    expect(refused.split("\n")).toEqual([
      "2 Runs match worker. Retry with one of them:",
      "  worker\tchecks\tstable", "    dure send checks/worker",
      "  worker\tsite\tstable", "    dure send site/worker",
      "Nothing was sent.",
    ]);
  });

  it("quotes a project's name that is not one plain word in a candidate's command", async () => {
    const { refusal: refused } = await unlisted("worker", [], twoProjects({ projects: { qa: "checks", web: "Site App" } }));
    expect(refused).toContain("  worker\tSite App\tstable\n    dure send 'Site App/worker'\n");
  });

  it("keeps a candidate's Agent ID when its project's name selects another one too", async () => {
    // Two projects the records give one name.
    const { refusal: refused } = await unlisted("worker", [], twoProjects({ projects: { qa: "site", web: "site" } }));
    expect(refused).toContain("  worker\tsite\tstable\n    dure send agent-term\n");
    expect(refused).toContain("  worker\tsite\tstable\n    dure send agent-web\n");
  });

  it("needs the backend's project names for project/name, and names an Agent without them by its name", async () => {
    const older = twoProjects({ answers: { "projects.list": new BackendTransportError("backend_transport_capability_missing") } });
    expect((await unlisted("site/worker", [], older)).refusal).toBe("Could not read the project names on backend " +
      "local (backend_transport_capability_missing) to find site/worker. Select the Agent by its Run name or Agent ID. " +
      "Nothing was sent.");
    expect((await unlisted("agent-web", [], older)).agent).toEqual({ id: "agent-web", name: "worker",
      runtimeBinding: { sessionId: "session-web", workspaceId: "workspace-web" } });
    const { refusal: refused } = await unlisted("worker", [], older);
    expect(refused).toContain("  worker\tqa\tstable\n    dure send agent-term\n");
  });
});

describe("dure send to a Session that the app's Agent list does not name", () => {
  it("never writes into a Chat runtime's Session; its Agent's conversation takes the text", async () => {
    const { agent, input, sendExactSession, f } = await unlisted("claude-chat-relay", ["--workspace", "workspace-chat"]);
    expect(agent).toEqual({ id: "agent-chat", name: "agent-chat", chat: true });
    expect(input.receipt.kind).toBe("structured_chat");
    expect(sendExactSession).not.toHaveBeenCalled();
    expect(f.requests.find((request) => request.operation === SHOW).body)
      .toEqual({ schemaVersion: 1, sessionId: "claude-chat-relay", workspaceId: "workspace-chat" });
  });

  it("queues the text in the conversation while its backend has not attached the Chat runtime yet", async () => {
    // Right after a backend starts, its row names the relay's Agent from the
    // runtime's launch record before recovery attaches it (#1893): the turn
    // waits for a provider, so the conversation queues the text.
    const { agent, input, sendExactSession, f } = await unlisted("claude-chat-relay", [], headless({ answers: {
      "agent_conversation.start_turn": refusal("agent_conversation_runtime_unavailable") } }));
    expect(agent).toEqual({ id: "agent-chat", name: "agent-chat", chat: true });
    expect(input.receipt).toMatchObject({ kind: "structured_chat", delivery: "queued" });
    expect(f.writes().map((request) => request.operation))
      .toEqual(["agent_conversation.start_turn", "agent_conversation.enqueue_turn"]);
    expect(sendExactSession).not.toHaveBeenCalled();
  });

  it.each([
    ["a Session no Chat runtime runs in", "session-plain", undefined],
    ["a Session on a backend that predates the Chat runtime row field", "claude-chat-relay",
      { [SHOW]: (request) => ({ schemaVersion: 1, session: sessionRow(request.body.sessionId, "workspace-chat") }) }],
    ["a Session the backend answers it cannot show", "session-missing",
      { [SHOW]: refusal("hmux_session_query_failed") }],
    ["a Session on a backend that cannot read Runs or Agent runtimes", "session-plain", {
      "agent_spawn.list": new BackendTransportError("backend_transport_capability_missing"),
      "agent_runtime.projection.inspect": new BackendTransportError("backend_transport_capability_missing") }],
  ])("writes to %s as an exact Session, as before", async (_case, target, answers) => {
    const { agent, input, sendExactSession, f } = await unlisted(target, [], headless({ answers }));
    expect(agent).toEqual({ name: target });
    expect(sendExactSession).toHaveBeenCalledTimes(1);
    expect(input.receipt).toEqual({ atomic: true });
    expect(f.writes()).toEqual([]);
  });

  it("leaves an exact Session's own failure to the exact-Session writer, which reported it", async () => {
    const exit = new Error("command exited with status 1");
    const sendExactSession = vi.fn(async () => { throw exit; });
    await expect(sendThroughBackend("session-plain", "hello", parseOpts(["hello"]), { sendExactSession }))
      .rejects.toBe(exit);
  });

  it("takes the target as an exact Session on a machine without a backend, asking nothing", async () => {
    const f = headless();
    const found = await findUnlistedTarget("worker", parseOpts(["hello"]), {
      backend: { error: { code: "backend_profiles_config_missing" } }, requestBackend: f.requestBackend,
    });
    expect(found).toEqual({ agent: "worker" });
    expect(f.requests).toEqual([]);
  });
});

describe("what dure send refuses before anything is written", () => {
  it.each([
    ["agent-chat", "agent_spawn.list"],
    ["agent-chat", "agent_runtime.projection.inspect"],
    ["claude-chat-relay", SHOW],
  ])("sends nothing to %s when the backend cannot answer %s", async (target, operation) => {
    const { refusal: refused, sendExactSession } = await unlisted(target, [], headless({ answers: {
      [operation]: new BackendTransportError("backend_transport_unavailable") } }));
    expect(refused).toBe(`Could not ask the backend what ${target} is (backend_transport_unavailable). Nothing was sent.`);
    expect(sendExactSession).not.toHaveBeenCalled();
  });

  it.each([
    ["is switching to another generation", "recovering"],
    ["changed while it was read, as when it restarts", "local_backend_descriptor_changed"],
  ])("sends nothing by a Session while its backend %s, and says to retry", async (_case, code) => {
    // Until the backend answers, nothing says whether the Session is a Chat
    // runtime's relay, whose terminal never feeds its conversation (#1893).
    const error = new LocalBackendError(code);
    const { refusal: refused, sendExactSession, f } = await unlisted("claude-chat-relay", [],
      { ...headless(), backend: { error } });
    expect(refused).toBe(`The backend cannot be used (${code}): ${error.message}. Nothing was sent.`);
    expect(refused).toContain("retry this operation");
    expect(sendExactSession).not.toHaveBeenCalled();
    expect(f.requests).toEqual([]);
  });

  it.each([["--no-enter"], ["--window-label", "main"]])("refuses %s, which only the app has, for a Chat agent", async (...flag) => {
    const { refusal: refused, f } = await unlisted("chatty", flag);
    expect(refused).toBe(`${flag[0]} ${flag[0] === "--no-enter" ? "edits a chat draft in the app" : "selects an app window"}; ` +
      "chatty takes this message through its conversation on the backend. Nothing was sent.");
    expect(f.writes()).toEqual([]);
  });
});

describe("dure send to an Agent its backend found", () => {
  /** runSendCommand with no app list, so every target is looked up on `f`. */
  async function command(args, { f = headless(), delivery = null, environment = {}, listBackends } = {}) {
    const stdout = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    // A second command in one test reports only its own output.
    stdout.mockClear();
    vi.spyOn(process.stderr, "write").mockImplementation(() => true);
    const failures = [];
    const c = {
      parseOptions: parseOpts, loadRegistry: () => ({ agents: [] }), resolveAgent: (_registry, query) => query,
      sendDelivery: vi.fn(async () => { if (delivery instanceof Error) throw delivery; return delivery; }),
      fail: (message) => failures.push(message), environment,
      sendExactSession: vi.fn(async (sessionId, _text, opts) =>
        ({ sessionId, workspaceId: opts.workspace, receipt: { atomic: true } })),
      sendTracked: vi.fn(async (_agent, _text, opts) => ({ sessionId: "session-term", workspaceId: "workspace-term",
        receipt: { kind: "durable_message", interactionId: "message.1", receiptPath: "/private/message.1.json",
          deliveries: [] }, opts })),
      targetBackend: async () => f.backend, namedBackend: async () => f.backend, requestBackend: f.requestBackend,
      ...(listBackends ? { listBackends } : {}),
    };
    await runSendCommand([...args], c);
    return { ...c, failures, f, printed: stdout.mock.calls.join("") };
  }

  it.each([["worker"], ["chatty"], ["worker", "--track"]])(
    "refuses a Session deadline when the backend names the agent %s", async (...target) => {
      const c = await command([...target, "run", "tests", "--deadline-ms", "5000"]);
      expect(c.sendExactSession).not.toHaveBeenCalled();
      expect(c.sendTracked).not.toHaveBeenCalled();
      expect(c.f.writes()).toEqual([]);
      expect(c.failures[0]).toContain("--deadline-ms");
    },
  );

  it("names a terminal Agent in the receipt and keeps the dure send header", async () => {
    const c = await command(["worker", "hello"]);
    expect(c.failures).toEqual([]);
    expect(c.printed).toContain("worker · written to PTY + Enter (one draft-guarded write)");
    expect(c.sendExactSession).toHaveBeenCalledWith("session-term", "[dure send · unregistered] hello",
      expect.objectContaining({ workspace: "workspace-term" }));
  });

  it.each([["site/worker"], ["agent-web"]])("names the Agent %s selects as project/name in the receipt", async (target) => {
    const c = await command([target, "hello"], { f: twoProjects() });
    expect(c.failures).toEqual([]);
    expect(c.printed).toContain("site/worker · written to PTY + Enter (one draft-guarded write)");
  });

  it("names a Chat agent as project/name in its receipt", async () => {
    const c = await command(["chatty", "hello"], { f: twoProjects() });
    expect(c.printed).toContain("checks/chatty chat · sent\n");
  });

  it("names a stopped Agent as project/name when it sends nothing", async () => {
    const c = await command(["site/worker", "hello"], { f: twoProjects({ agents: { "agent-web": { state: "closed" } } }) });
    expect(c.failures).toEqual(["site/worker has no running chat or terminal on this backend (closed:stopped). " +
      "Nothing was sent. See it with dure runs show agent-web."]);
  });

  it("names a Chat agent's conversation delivery and keeps the dure send header", async () => {
    const c = await command(["agent-chat", "hello"], { f: sendBackend() });
    expect(c.printed).toContain("agent-chat chat · sent\n");
    expect(c.printed).not.toContain("PTY");
    expect(c.f.writes()[0].body.input).toBe("[dure send · unregistered] hello");
  });

  it("reports a terminal Agent's Session as JSON", async () => {
    const c = await command(["worker", "--json", "hello"]);
    expect(JSON.parse(c.printed)).toEqual({ apiVersion: "dure.send/v1", ok: true,
      target: { agentId: "agent-term", sessionId: "session-term", workspaceId: "workspace-term" },
      receipt: { atomic: true },
      timeline: { stage: "untracked", queuedAtMs: null,
        wake: { state: "untracked", atMs: null, reasonCode: null },
        wokeAtMs: null, readAtMs: null, acknowledgedAtMs: null } });
  });

  it("says it woke a dormant Chat agent", async () => {
    const c = await command(["chatty", "hello"], { f: headless({ agents: { "agent-chat": dormantChat() } }) });
    expect(c.failures).toEqual([]);
    expect(c.printed).toContain("chatty chat · sent after waking it\n");
  });

  it("reports that it woke a dormant Chat agent as JSON", async () => {
    const c = await command(["chatty", "--json", "hello"], { f: headless({ agents: { "agent-chat": dormantChat() } }) });
    expect(JSON.parse(c.printed).receipt).toEqual({ kind: "structured_chat", delivery: "sent", woke: true,
      inputId: c.f.writes()[0].body.clientMessageId });
  });

  it("reports a Chat agent's conversation receipt as JSON", async () => {
    const c = await command(["agent-chat", "--json", "hello"], { f: sendBackend() });
    expect(JSON.parse(c.printed)).toEqual({ apiVersion: "dure.send/v1", ok: true,
      target: { agentId: "agent-chat", sessionId: "claude-chat-conversation" },
      receipt: { kind: "structured_chat", delivery: "sent", inputId: c.f.writes()[0].body.clientMessageId },
      timeline: { stage: "woke", queuedAtMs: expect.any(Number),
        wake: { state: "triggered", atMs: expect.any(Number), reasonCode: null },
        wokeAtMs: expect.any(Number), readAtMs: null, acknowledgedAtMs: null } });
  });

  describe("a message queued for a Chat agent whose provider is gone (#2954)", () => {
    const PARKED = "managed_provider_launch_failed: codex: thread/resume refused attempt 2";
    const WORDS = "agent-chat couldn't restart. Codex said: “thread/resume refused attempt 2”. The message stays " +
      "queued; don't send it again. Resume it with: dure runs resume agent-chat --confirm-restart --backend local";
    const QUEUED = "\x1b[32m✓\x1b[0m agent-chat chat · queued\n";
    const FOLLOW = "dure transcript agent-chat --backend local";
    const TRACK = `Track: ${FOLLOW}\n`;
    const RELAUNCHING = "Queued in agent-chat's conversation until its provider runs again. Don't send it again.";
    const FOR_TURN = "Queued in agent-chat's conversation until a turn can take it. Don't send it again.";
    const exited = (reason) => ({ body: { type: "lifecycle", state: "session_exited", detail: JSON.stringify({ reason }) } });
    /** A backend that queues a message for agent-chat, whose provider exited
     * for `reason` and isn't running. */
    function gone(reason) {
      const f = sendBackend({ delivers: true, queues: "", providerGone: true });
      appendTimelineRow(f, exited(reason));
      return f;
    }
    /** What the send read beyond the message's own conversation input. */
    const widerReads = (f) => f.requests.filter(({ operation, body }) =>
      operation === "sessions.list" || (operation === "agent_conversation.read" && body.limit > 1));

    it("says why it couldn't restart and how to resume it, in the words of dure wait --message", async () => {
      const c = await command(["agent-chat", "hello"], { f: gone(PARKED) });
      expect(c.failures).toEqual([]);
      expect(c.printed).toBe(`${QUEUED}${WORDS}\n${TRACK}`);
      expect(c.f.writes()).toHaveLength(1);
    });

    it("reports it beside the receipt as JSON, and leaves the receipt as it was", async () => {
      const c = await command(["agent-chat", "--json", "hello"], { f: gone(PARKED) });
      expect(JSON.parse(c.printed)).toEqual({ apiVersion: "dure.send/v1", ok: true,
        target: { agentId: "agent-chat", sessionId: "claude-chat-conversation" },
        receipt: { kind: "structured_chat", delivery: "queued", inputId: c.f.writes()[0].body.clientMessageId },
        timeline: { stage: "queued", queuedAtMs: expect.any(Number),
          wake: { state: "queued", atMs: expect.any(Number), reasonCode: "provider_not_running" },
          wokeAtMs: null, readAtMs: null, acknowledgedAtMs: null },
        diagnostic: { reason: "restart_failed", message: WORDS, follow: FOLLOW } });
    });

    it("says it above the tracking line of a tracked message", async () => {
      const c = await command(["agent-chat", "--track", "hello"], { f: gone(PARKED), environment: scratchHome() });
      expect(c.failures).toEqual([]);
      const [receipt, why, track] = c.printed.split("\n");
      expect(`${receipt}\n`).toBe(QUEUED);
      expect(why).toBe(WORDS);
      expect(track).toMatch(/^Track: dure wait --message /);
    });

    it("says that its agent waits for its account to be signed in again", async () => {
      const f = gone("exit 1");
      const listed = [];
      const listSessions = async (query) => {
        listed.push(query);
        return { kind: "dure.sessions.list", sessions: [{ chatRuntime: { agentId: "agent-chat",
          interactionSessionId: "claude-chat-conversation", name: "fix-12",
          reasonCode: "codex_app_server_credential_unavailable" } }] };
      };
      const { input } = await sendThroughBackend({ id: "agent-chat", name: "agent-chat", chat: true }, "hello",
        parseOpts(["hello"]), { backend: f.backend, requestBackend: f.requestBackend, listSessions });
      expect(input.receipt).toMatchObject({ kind: "structured_chat", delivery: "queued" });
      expect(input.diagnostic).toEqual({ reason: "login_required", message: "fix-12 is waiting for its account to be " +
        "signed in again, so the message stays queued until it is. The session's provider says nobody is signed in " +
        "to its account. Do not resend it: it runs once the agent can.", follow: FOLLOW });
      expect(listed).toEqual([expect.objectContaining({ action: "list", backend: f.backend, prioritized: [] })]);
    });

    it("says that it waits for its provider while Dure is still starting that again", async () => {
      expect((await command(["agent-chat", "hello"], { f: gone("exit 143") })).printed)
        .toBe(`${QUEUED}${RELAUNCHING}\n${TRACK}`);
    });

    it("says the same in the JSON report", async () => {
      const c = await command(["agent-chat", "--json", "hello"], { f: gone("exit 143") });
      expect(JSON.parse(c.printed).diagnostic).toEqual({ reason: "chat_input_queued", message: RELAUNCHING, follow: FOLLOW });
    });

    it("still reports the message queued when what it waits on can't be read", async () => {
      const f = gone(PARKED);
      const request = f.requestBackend;
      f.requestBackend = async (profile, message, options) => {
        if (message.operation === "agent_conversation.read" && message.body.limit > 1) throw refusal("backend_busy");
        return request(profile, message, options);
      };
      const c = await command(["agent-chat", "hello"], { f });
      expect(c.failures).toEqual([]);
      expect(c.printed).toBe(`${QUEUED}${RELAUNCHING}\n${TRACK}`);
    });

    it("says that a message waits for a turn that can take it, and reads nothing more for it (#4189)", async () => {
      const f = sendBackend({ delivers: true, queues: "" });
      appendTimelineRow(f, exited(PARKED));
      const c = await command(["agent-chat", "hello"], { f });
      expect(c.printed).toBe(`${QUEUED}${FOR_TURN}\n${TRACK}`);
      expect(widerReads(f)).toEqual([]);
    });

    it("says that a turn took the message when a repeated send finds it dispatched (#4189)", async () => {
      const f = sendBackend({ delivers: true, queues: "" });
      const args = ["agent-chat", "--idempotency-key", "again", "--json", "hello"];
      await command(args, { f });
      for (const { receipt } of f.inputs.values()) receipt.state = "dispatched";
      const { receipt, diagnostic } = JSON.parse((await command(args, { f })).printed);
      expect(receipt.delivery).toBe("queued");
      expect(diagnostic).toEqual({ reason: "chat_input_dispatched",
        message: "A turn of agent-chat took it from the queue. Don't send it again.", follow: FOLLOW });
    });

    it("follows a tracked message queued behind a running turn by its receipt (#4189)", async () => {
      const c = await command(["agent-chat", "--track", "--json", "hello"],
        { f: sendBackend({ delivers: true, queues: "" }), environment: scratchHome() });
      const { receipt, diagnostic } = JSON.parse(c.printed);
      expect(diagnostic).toEqual({ reason: "chat_input_queued", message: FOR_TURN,
        follow: `dure wait --message ${receipt.receiptPath} --json` });
    });

    it("reads the listing and the conversation's end once for a provider that is gone", async () => {
      const { f } = await command(["agent-chat", "hello"], { f: gone(PARKED) });
      expect(widerReads(f).map(({ operation }) => operation)).toEqual(["sessions.list", "agent_conversation.read"]);
    });

    it("gives those two reads one time limit, so a slow backend can't hold the receipt", async () => {
      const f = gone(PARKED);
      const request = f.requestBackend;
      const limits = [];
      f.requestBackend = async (profile, message, options) => {
        if (widerReads({ requests: [message] }).length > 0) limits.push(options?.signal);
        return request(profile, message, options);
      };
      await command(["agent-chat", "hello"], { f });
      expect(limits).toHaveLength(2);
      expect(limits[0]).toBeInstanceOf(AbortSignal);
      expect(limits[1]).toBe(limits[0]);
    });
  });

  it("reads the send delivery its Run chose for the Agent a name selects, and keeps to the inbox", async () => {
    const c = await command(["worker", "hello"], { delivery: "inbox" });
    expect(c.failures).toEqual([]);
    const found = { id: "agent-term", name: "worker",
      runtimeBinding: { sessionId: "session-term", workspaceId: "workspace-term" } };
    expect(c.sendDelivery).toHaveBeenCalledWith(found, c.f.backend);
    expect(c.sendTracked).toHaveBeenCalledWith(found, "hello", expect.anything(), c.f.backend);
    expect(c.sendExactSession).not.toHaveBeenCalled();
  });

  it.each([["its Run name", "chatty"], ["its Agent ID", "agent-chat"], ["its Run operation ID", "op-agent-chat"],
    ["its runtime's Session", "claude-chat-relay"]])(
    "takes a tracked message to a Chat agent named by %s in its conversation, and keeps its tracking file",
    async (_case, target) => {
      const environment = scratchHome();
      const c = await command([target, "--track", "--json", "hello"], { environment });
      expect(c.failures).toEqual([]);
      expect(c.sendTracked).not.toHaveBeenCalled();
      const [start] = c.f.writes();
      expect(start).toMatchObject({ operation: "agent_conversation.start_turn",
        body: { input: "[dure send · unregistered] hello" } });
      const { receipt } = JSON.parse(c.printed);
      expect(receipt).toEqual({ kind: "structured_chat", delivery: "sent", inputId: start.body.clientMessageId,
        receiptPath: path.join(environment.DURE_HOME, "message-receipts", `${start.body.clientMessageId}.json`) });
      expect(fs.statSync(receipt.receiptPath).mode & 0o077).toBe(0);
      expect(fs.readFileSync(receipt.receiptPath, "utf8")).not.toContain("hello");
      expect(readMessageTracking(receipt.receiptPath)).toMatchObject({ apiVersion: "dure.chat-input-tracking/v1",
        backendId: "local", agentId: "agent-chat", interactionSessionId: "claude-chat-conversation",
        messageIds: { direct: start.body.clientMessageId }, cursor: { epoch: "timeline-1", sequence: 0 } });
    });

  it("names the tracking file to wait on after a Chat agent's receipt", async () => {
    const c = await command(["chatty", "--track", "hello"], { environment: scratchHome() });
    expect(c.printed).toMatch(/chatty chat · sent\nTrack: dure wait --message ".*message-receipts.*\.json" --json\n$/);
  });

  it("wakes a dormant Chat agent for a tracked message too, sends it once and keeps its tracking file", async () => {
    const c = await command(["chatty", "--track", "--json", "hello"],
      { environment: scratchHome(), f: headless({ agents: { "agent-chat": dormantChat() } }) });
    expect(c.failures).toEqual([]);
    expect(c.f.operations().filter((op) => op === WAKE)).toHaveLength(1);
    expect(c.f.writes()).toHaveLength(1);
    const { receipt } = JSON.parse(c.printed);
    expect(receipt).toMatchObject({ kind: "structured_chat", delivery: "sent", woke: true });
    expect(fs.existsSync(receipt.receiptPath)).toBe(true);
  });

  it.each([["without --track", []], ["with --track", ["--track"]]])(
    "refuses --replaces %s to a Chat agent, whose conversation has no inbox", async (_case, track) => {
      const c = await command(["chatty", ...track, "--replaces", "status", "hello"], { environment: scratchHome() });
      expect(c.failures).toEqual(["chatty is a Chat agent: dure send reaches it through its conversation, which " +
        "has no inbox for --replaces. Send without --replaces; dure transcript agent-chat shows the conversation. " +
        "Nothing was sent."]);
      expect(c.sendTracked).not.toHaveBeenCalled();
      expect(c.f.writes()).toEqual([]);
    });

  it.each([["without --track", []], ["with --track", ["--track"]]])(
    "refuses a Chat agent whose Run chose inbox delivery, which it has no inbox for now, %s", async (_case, track) => {
      const environment = scratchHome();
      const c = await command(["chatty", ...track, "hello"], { delivery: "inbox", environment });
      expect(c.failures).toEqual(["chatty takes dure send only through its durable inbox, as chosen when its Run " +
        "started, and it runs as a Chat agent now, which has no inbox. Nothing was sent."]);
      expect(c.sendDelivery).toHaveBeenCalledTimes(1);
      expect(c.sendTracked).not.toHaveBeenCalled();
      expect(c.f.writes()).toEqual([]);
      expect(fs.existsSync(path.join(environment.DURE_HOME, "message-receipts"))).toBe(false);
    });

  it.each([
    ["chatty", [], "Retry."], ["chatty", ["--track"], "Retry."], ["worker", [], "Retry, or send with --track."],
  ])("offers --track after %s's delivery choice could not be read only where it skips that read (%j)",
    async (target, track, advice) => {
      const c = await command([target, ...track, "hello"], { delivery: new Error("backend_transport_timeout") });
      expect(c.failures).toEqual([`Could not read how ${target} takes dure send input: backend_transport_timeout. ` +
        `Nothing was sent. ${advice}`]);
      expect(c.sendTracked).not.toHaveBeenCalled();
      expect(c.f.writes()).toEqual([]);
    });

  describe("when the answer to its wake or its message is lost", () => {
    const INSPECT = "agent_runtime.projection.inspect";
    const lostWake = () => new BackendTransportError("backend_transport_timeout");
    const awake = runtimeOf("agent-chat", { interactionProfile: "structured_protocol" });
    const count = (f, operation) => f.operations().filter((op) => op === operation).length;

    it.each([["untracked", []], ["tracked", ["--track"]]])(
      "%s: sends nothing and says how to check the wake, which the JSON report names as its cause", async (_case, track) => {
        const environment = scratchHome();
        const c = await command(["chatty", ...track, "--json", "hello"], { environment, f: wakeLeaves(lostWake(), asleep) });
        const { error } = JSON.parse(c.printed);
        expect(error).toEqual({ code: "dure_send_target_unavailable", deliveryState: "not_sent",
          message: "Dure could not confirm whether the backend woke chatty (backend_transport_timeout). Nothing was " +
            "sent. Check it with dure runtime get agent-chat --backend local, then send again.",
          cause: { code: "backend_transport_timeout", message: "the backend request exceeded its deadline" } });
        expect(count(c.f, WAKE)).toBe(1);
        // One read to find it, one after the wake failed.
        expect(count(c.f, INSPECT)).toBe(2);
        expect(c.f.writes()).toEqual([]);
        expect(fs.existsSync(path.join(environment.DURE_HOME, "message-receipts"))).toBe(false);
      });

    it.each([["untracked", []], ["tracked", ["--track"]]])(
      "%s: sends once, after one wake, when the read after it shows the same chat ready", async (_case, track) => {
        const c = await command(["chatty", ...track, "--json", "hello"],
          { environment: scratchHome(), f: wakeLeaves(lostWake(), awake) });
        expect(c.failures).toEqual([]);
        expect(JSON.parse(c.printed).receipt).toMatchObject({ kind: "structured_chat", delivery: "sent" });
        expect(JSON.parse(c.printed).receipt.woke).toBeUndefined();
        expect(count(c.f, WAKE)).toBe(1);
        expect(c.f.writes()).toHaveLength(1);
      });

    it("does not send to another Agent's chat that the read after the wake shows", async () => {
      const c = await command(["chatty", "--json", "hello"],
        { f: wakeLeaves(lostWake(), runtimeOf("agent-other", { interactionProfile: "structured_protocol" })) });
      expect(JSON.parse(c.printed).error).toMatchObject({ code: "dure_send_target_unavailable", deliveryState: "not_sent" });
      expect(count(c.f, WAKE)).toBe(1);
      expect(c.f.writes()).toEqual([]);
    });

    it("tells a lost wake from an Agent its backend reads as not running, which has no cause", async () => {
      const c = await command(["chatty", "--json", "hello"], { f: headless({ agents: { "agent-chat": { state: "closed" } } }) });
      const { error } = JSON.parse(c.printed);
      expect(error).toEqual({ code: "dure_send_target_unavailable", deliveryState: "not_sent",
        message: "chatty has no running chat or terminal on this backend (closed:stopped). Nothing was sent. " +
          "See it with dure runs show agent-chat." });
      expect(c.f.operations()).not.toContain(WAKE);
      expect(c.f.writes()).toEqual([]);
    });

    it("writes once after one wake when the message's answer is lost, and a repeat with its key only reads it", async () => {
      const f = headless({ agents: { "agent-chat": dormantChat() } });
      const request = f.requestBackend;
      let lose = true;
      f.requestBackend = async (...args) => {
        const response = await request(...args);
        if (lose && args[1].operation === "agent_conversation.start_turn") throw new BackendTransportError("backend_transport_timeout");
        return response;
      };
      const send = async () => {
        vi.restoreAllMocks();
        return JSON.parse((await command(["chatty", "--json", "--idempotency-key", "lost", "hello"], { f })).printed);
      };
      const first = await send();
      expect(first.error).toMatchObject({ code: "chat_input_uncertain", deliveryState: "outcome_unknown" });
      expect(first.error.message).toContain("Read it with dure transcript agent-chat before sending again with " +
        "--idempotency-key lost.");
      lose = false;
      expect((await send()).receipt.delivery).toBe("sent");
      expect(count(f, WAKE)).toBe(1);
      expect(f.writes()).toHaveLength(1);
    });
  });

  it("keeps no tracking file for a tracked message the backend refused", async () => {
    const environment = scratchHome();
    const c = await command(["chatty", "--track", "hello"], { environment,
      f: headless({ answers: { "agent_conversation.start_turn": refusal("agent_conversation_not_found") } }) });
    expect(c.failures).toEqual(["The backend refused the message to agent-chat (agent_conversation_not_found). " +
      "Nothing was sent."]);
    expect(fs.readdirSync(path.join(environment.DURE_HOME, "message-receipts"))).toEqual([]);
  });

  it("keeps the tracking file of a tracked message whose outcome is unknown, and says to read it there", async () => {
    const environment = scratchHome();
    const c = await command(["chatty", "--track", "hello"], { environment,
      f: headless({ answers: { "agent_conversation.start_turn": new BackendTransportError("backend_transport_timeout") } }) });
    const [kept] = fs.readdirSync(path.join(environment.DURE_HOME, "message-receipts"));
    expect(c.failures).toEqual([expect.stringContaining("delivery is uncertain and was not retried. Read what became " +
      `of it with dure wait --message ${JSON.stringify(path.join(environment.DURE_HOME, "message-receipts", kept))} ` +
      "--timeout 0 --json, and do not resend.")]);
  });

  describe("to a target that names no Agent there", () => {
    const missing = { [SHOW]: refusal("hmux_session_query_failed") };
    const noAgent = "No Run record, managed Agent ID or bound Session on backend local matches mac-lead. List live " +
      "Sessions with dure ls --alive, or select the backend that runs it with --backend.";
    /** What the Session lookup of `target` is told its backend said. */
    async function told(args = [], { target = "mac-lead", environment = { DURE_AGENT_ID: "agent-chat" },
      capabilities = [], answers, ...rest } = {}) {
      const f = headless({ answers: { ...missing, ...answers }, ...rest });
      f.backend.profile.expected.capabilities.push(...capabilities);
      const c = await command([target, ...args, "hello"], { f, environment });
      const [call] = [...c.sendExactSession.mock.calls, ...c.sendTracked.mock.calls];
      expect(call[0]).toBe(target);
      return call[2].notAgent;
    }

    it.each([["", []], [" of a tracked message", ["--track"]]])(
      "tells the Session lookup%s what the backend said, and how an agent on a computer or another backend is reached",
      async (_case, track) => {
        expect(await told(track, { capabilities: [CLIENT_OUTBOX_CAPABILITY] })).toBe(
          `${noAgent} If it runs on a computer that uses this backend, use dure send --to-client mac-lead instead. ` +
          "If it runs on another backend that computer uses, use dure send --to-client --via <profile> <agent-id>, " +
          "with the computer's profile ID for that backend and the Agent ID there, once the person at the computer " +
          "allows it with dure profiles messages <this backend's profile> relay <profile> on.");
      });

    it.each([
      ["outside an agent, which --to-client sends from", { environment: {}, capabilities: [CLIENT_OUTBOX_CAPABILITY] }],
      ["on a backend that keeps no messages for a computer", {}],
    ])("names no --to-client %s", async (_case, scope) => {
      expect(await told([], scope)).toBe(noAgent);
    });

    it("names no --to-client for a Session bound to an Agent here that has no managed runtime", async () => {
      expect(await told([], { target: "session-old", owners: { "session-old": ["agent-old"] },
        capabilities: [CLIENT_OUTBOX_CAPABILITY] })).toBe(
        "Session session-old is bound to Agent agent-old, which has no managed runtime on backend local.");
    });

    it("says nothing of an Agent when the backend cannot look one up", async () => {
      expect(await told([], { answers: {
        "agent_spawn.list": new BackendTransportError("backend_transport_capability_missing") } })).toBeUndefined();
    });

    it.each([
      ["a multi-word name", "dure lead", "dure send --to-client 'dure lead'"],
      ["a project/name selector", "dure/lead-mobile", "dure send --to-client dure/lead-mobile"],
    ])("names --to-client and --via when %s is not found on a backend with a client outbox", async (_case, target, expected) => {
      const f = headless({ answers: missing });
      f.backend.profile.expected.capabilities.push(CLIENT_OUTBOX_CAPABILITY);
      const c = await command([target, "hello"], { f, environment: { DURE_AGENT_ID: "agent-chat" } });
      expect(c.failures).toHaveLength(1);
      expect(c.failures[0]).toContain(`If it runs on a computer that uses this backend, use ${expected} instead.`);
      expect(c.failures[0]).toContain("dure send --to-client --via <profile> <agent-id>");
      expect(c.sendExactSession).not.toHaveBeenCalled();
    });

    it("names configured remote backends when an unlisted target is not found on this backend", async () => {
      const f = headless({ answers: missing });
      const one = await command(["remote-lead", "hello"], { f, listBackends: () => ["local", "vm-1"] });
      expect(one.sendExactSession.mock.calls[0][2].notAgent).toContain(
        "If it runs on configured backend vm-1, use dure send --backend vm-1 remote-lead (or list all with dure ls --all-backends --alive).");
      const many = await command(["dure lead", "hello"], { f, listBackends: () => ["local", "build-box", "vm-1"] });
      expect(many.failures).toHaveLength(1);
      expect(many.failures[0]).toContain(
        "If it runs on another configured backend (build-box, vm-1), find it with dure ls --all-backends --alive and send with dure send --backend <profile> 'dure lead'.");
      // More than 5 other configured backends are truncated cleanly.
      const overflow = await command(["dure lead", "hello"], {
        f, listBackends: () => ["local", "b1", "b2", "b3", "b4", "b5", "b6", "b7"],
      });
      expect(overflow.failures[0]).toContain(
        "If it runs on another configured backend (b1, b2, b3, b4, b5 and 2 more), find it with dure ls --all-backends --alive and send with dure send --backend <profile> 'dure lead'.");
      // Leading-dash targets are guarded with --.
      const dashed = await command(["--", "-weird", "hello"], { f, listBackends: () => ["local", "vm-1"] });
      expect(dashed.failures[0]).toContain("dure send --backend vm-1 -- -weird");
      // Explicit --backend suppresses suggestions to try other configured backends.
      const explicit = await command(["--backend", "local", "dure lead", "hello"], {
        f, listBackends: () => ["local", "vm-1"],
      });
      expect(explicit.failures[0]).not.toContain("configured backend");
    });

    it("passes the real host environment to listBackends even when targeting another backend", async () => {
      const remoteF = headless({ answers: missing });
      remoteF.backend.profile.id = "remote-a";
      remoteF.backend.profile.transport = { kind: "ssh", host: "remote-a" };
      const seenEnvs = [];
      const hostEnv = { DURE_HOME: "/tmp/disposable-dure-home", DURE_AGENT_ID: "agent-host" };
      const c = await command(["dure lead", "hello"], {
        f: remoteF,
        environment: hostEnv,
        listBackends: (env) => { seenEnvs.push(env); return ["local", "remote-a", "remote-b"]; },
      });
      expect(seenEnvs).toEqual([hostEnv]);
      expect(c.failures[0]).toContain("another configured backend (local, remote-b)");
    });

    it("reads configuredBackendProfileIds from throwaway DURE_HOME and HOME without touching live home", async () => {
      const writeCatalog = (dir, ids) => {
        fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
        fs.chmodSync(dir, 0o700);
        const catalogPath = path.join(dir, "backend-profiles.json");
        fs.writeFileSync(catalogPath, JSON.stringify({
          schemaVersion: 1,
          kind: "dure.backend_profiles",
          profiles: ids.map((id) => ({
            id,
            transport: { kind: "local", endpoint: localEndpoint(`/tmp/${id}.sock`) },
            auth: { kind: "peer" },
            trust: { kind: "local_peer" },
            expected: {
              backendId: `backend-${id}`,
              generation: "generation:one",
              protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } },
              capabilities: [],
            },
          })),
        }), { mode: 0o600 });
      };
      const dureEnv = scratchHome();
      writeCatalog(dureEnv.DURE_HOME, ["local", "vm-a"]);
      expect(await configuredBackendProfileIds(dureEnv)).toEqual(["local", "vm-a"]);

      if (process.platform !== "win32") {
        const fakeHome = scratchHome().DURE_HOME;
        writeCatalog(path.join(fakeHome, ".dure"), ["local", "vm-b"]);
        expect(await configuredBackendProfileIds({ HOME: fakeHome })).toEqual(["local", "vm-b"]);
      }
      expect(await configuredBackendProfileIds({ DURE_HOME: path.join(scratchHome().DURE_HOME, "missing") })).toEqual([]);
    });

    // The answer line `dure send 970661a0 <text>` of a message from an agent
    // of a computer that reads this backend (#2924).
    describe("by the beginning of an Agent ID, as an answer line names an agent of a computer", () => {
      const ENTRY = "0".repeat(32);
      const MAC = { clientId: "computer-0123456789", label: "mac" };
      const LAPTOP = { clientId: "computer-9876543210", label: "laptop" };
      const HERE = `agent-970661a0${"1".repeat(24)}`;
      /** dure send `target` hello inside an agent, on a backend whose outbox
       * `clients` read, and with `here`, the Agents this backend runs. A send
       * that names no computer goes to the only one, as the backend picks it
       * for an agent no computer's agent started. */
      async function sent(target, clients, { args = [], here = {} } = {}) {
        const pick = (named) => named ?? (clients.length === 1 ? clients[0].clientId
          : refusal(clients.length ? "client_outbox_client_ambiguous" : "client_outbox_no_linked_client"));
        const f = headless({ ...here, answers: { ...missing, "client_outbox.clients": { schemaVersion: 1, clients },
          "client_outbox.send": ({ body }) => {
            const clientId = pick(body.clientId);
            return clientId instanceof Error ? clientId : { schemaVersion: 1, entryId: ENTRY, clientId, state: "queued" };
          } } });
        f.backend.profile.expected.capabilities.push(CLIENT_OUTBOX_CAPABILITY);
        return command([target, ...args, "hello"], { f, environment: { DURE_AGENT_ID: "agent-chat" } });
      }
      const outbox = (c) => c.f.requests.filter((request) => request.operation.startsWith("client_outbox."));

      // The receipt names the agent and the entry as text names IDs, by their beginnings.
      it.each([["970661a0", "970661a0"], ["agent-970661a0", "agent-970661a0"], [`agent-970661a0${"0".repeat(24)}`, "970661a0"]])(
        "leaves %s for the agent of the one computer that reads this backend", async (target, shown) => {
          const c = await sent(target, [MAC]);
          expect(c.failures).toEqual([]);
          // As dure send --to-client sends it: the backend picks the computer.
          expect(outbox(c).map((request) => request.body)).toEqual([{ schemaVersion: 1, recipient: { name: target },
            content: { kind: "message", text: "hello" }, sender: { agentId: "agent-chat" } }]);
          expect(c.printed).toBe(`Left for ${shown} on computer ${MAC.clientId}: entry 00000000, queued. ` +
            "That computer delivers it to its agent's inbox when it next reads this backend.\n");
          expect(c.sendExactSession).not.toHaveBeenCalled();
        });

      it("refuses with client_outbox_client_ambiguous when two computers read this backend, naming each for --client",
        async () => {
          const c = await sent("970661a0", [MAC, LAPTOP], { args: ["--json"] });
          expect(JSON.parse(c.printed).error).toMatchObject({ code: "client_outbox_client_ambiguous",
            message: `Several computers take messages from this backend: ${MAC.clientId} ("mac"), ${LAPTOP.clientId} ` +
              '("laptop"). Name one with dure send --to-client 970661a0 --client ID <text>. Nothing was sent.' });
          expect(outbox(c).map((request) => request.operation)).toEqual(["client_outbox.send", "client_outbox.clients"]);
          expect(c.sendExactSession).not.toHaveBeenCalled();
        });

      it("sends to the Agent here whose ID begins so, and asks no computer", async () => {
        const c = await sent("970661a0", [MAC], { here: { agents: { [HERE]: terminal("here") },
          // A Run's operation shares its Agent's random part, as the backend issues them.
          runs: [runOf({ agentId: HERE, name: "here", workspaceId: "workspace-here",
            operationId: HERE.replace("agent-", "spawn-") })] } });
        expect(c.failures).toEqual([]);
        expect(c.sendExactSession).toHaveBeenCalledWith("session-here", expect.any(String),
          expect.objectContaining({ workspace: "workspace-here" }));
        expect(outbox(c)).toEqual([]);
      });

      it.each([
        ["when no computer reads this backend", "970661a0", [], [], ["client_outbox.send"]],
        ["for a name", "mac-lead", [MAC], [], []],
        ["for a tracked message", "970661a0", [MAC], ["--track"], []],
      ])("leaves the target to the Session lookup as before %s", async (_case, target, clients, args, asked) => {
        const c = await sent(target, clients, { args });
        expect([...c.sendExactSession.mock.calls, ...c.sendTracked.mock.calls][0][0]).toBe(target);
        expect(outbox(c).map((request) => request.operation)).toEqual(asked);
        expect(c.printed).not.toContain("Left for");
      });
    });
  });

  it("refuses --workspace that is not the one the Agent runs in", async () => {
    const c = await command(["worker", "--workspace", "workspace-other", "hello"]);
    expect(c.failures).toEqual(["--workspace does not match the selected Agent session"]);
    expect(c.sendExactSession).not.toHaveBeenCalled();
  });
});

describe("dure send to the beginning of an Agent ID only its backend names (#2924)", () => {
  const part = (head) => head.padEnd(32, "0");
  const builder = (head, name = "builder") => runOf({ agentId: `agent-${part(head)}`,
    operationId: `spawn-${part(head)}`, name, workspaceId: "workspace-term" });

  it("writes to the one Agent it fits", async () => {
    const f = sendBackend({ agents: { [`agent-${part("970661a0")}`]: terminal("term") },
      runs: [builder("970661a0"), builder("12345678", "other")] });
    const { agent, sendExactSession } = await unlisted("970661", [], f);
    expect(agent.id).toBe(`agent-${part("970661a0")}`);
    expect(sendExactSession.mock.calls).toEqual([termWrite]);
  });

  it("sends nothing to a beginning several Agents fit, and names each with the send that reaches only it", async () => {
    const { refusal, sendExactSession } = await unlisted("970661", [],
      sendBackend({ runs: [builder("970661a0"), builder("970661ff")] }));
    // --json carries the message too, which keeps whole IDs.
    expect(refusal).toBe(["2 Runs match 970661. Retry with one of them:",
      "  builder\tqa\tsucceeded", `    dure send agent-${part("970661a0")}`,
      "  builder\tqa\tsucceeded", `    dure send agent-${part("970661ff")}`,
      "Nothing was sent."].join("\n"));
    expect(sendExactSession).not.toHaveBeenCalled();
  });

  it("follows a backend switch during read-only unlisted target lookup (#2689)", async () => {
    const f = headless();
    const oldBackend = {
      ...f.backend,
      profile: {
        ...f.backend.profile,
        transport: { kind: "local", endpoint: { kind: "unix_socket", path: "/tmp/cp.old.sock" } },
        expected: { ...f.backend.profile.expected, generation: "local-v1-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" },
      },
    };
    const newBackend = {
      ...f.backend,
      profile: {
        ...f.backend.profile,
        transport: { kind: "local", endpoint: { kind: "unix_socket", path: "/tmp/cp.new.sock" } },
        expected: { ...f.backend.profile.expected, generation: "local-v1-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb" },
      },
    };
    const seen = [];
    const requestBackend = async (profile, request, options) => {
      seen.push([profile.expected.generation, request.operation]);
      if (profile.expected.generation === oldBackend.profile.expected.generation) {
        throw new BackendTransportError("backend_transport_unavailable");
      }
      return f.requestBackend(profile, request, options);
    };

    const found = await findUnlistedTarget("worker", parseOpts(["hello"]), {
      backend: oldBackend,
      pickBackend: async () => newBackend,
      requestBackend,
      pause: async () => {},
    });

    expect(found.refusal).toBeUndefined();
    expect(found.agent).toMatchObject({ id: "agent-term", name: "worker" });
    expect(seen[0]).toEqual([oldBackend.profile.expected.generation, "agent_spawn.list"]);
    expect(seen[1]).toEqual([newBackend.profile.expected.generation, "agent_spawn.list"]);
  });
});

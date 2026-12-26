import { BackendTransportError } from "../../cli/lib/backend-transport.mjs";
import { agentNameKey } from "../../cli/lib/client-registry.mjs";
import { DELIVER_INPUT_CAPABILITY } from "../../cli/lib/chat-input.mjs";
import { NATIVE_SESSION_RESOLVE_CAPABILITY as NATIVE_SESSION_RESOLVE } from "../../cli/lib/run-agent-selection.mjs";
import { BOUNDED_BACKEND_SESSION_CATALOG_CAPABILITY as LISTS_ASKED_FIRST } from "../../cli/lib/session-query.mjs";
import { hmuxSession } from "../lib/dure-session-test-fixture.mjs";

// A backend as `dure send` asks it about a target the app's Agent list does
// not name: its Run records, its projects' names, each Agent's runtime, the
// Agents bound to a Session, a Session's row and a Chat agent's conversation.

export const SHOW = "sessions.show";

export const binding = {
  schemaVersion: 1, agentId: "agent-chat", providerId: "claude", interactionSessionId: "claude-chat-conversation",
  runtime: { runtimeGeneration: "claude-runtime-1", providerEpoch: "claude-query-1" },
};

/** Where a dormant runtime stopped: the operation and journal revision a
 * wake is fenced to. */
export const SLEEP = { operationId: "sleep-1", journalRevision: 2 };

/** `agent_runtime.projection.inspect` for `agentId`, shaped as a current
 * backend answers it. `agent` says how the Agent runs now: in Chat
 * (`structured_protocol`), in a terminal Session (`native_cli`), dormant in
 * either (`state: "dormant"`, stopped at SLEEP and waiting for a wake),
 * closed, or not at all (undefined). */
export function runtimeOf(agentId, agent) {
  if (!agent) return { schemaVersion: 1, state: "unmanaged", agentId };
  if (agent.state === "closed") return { schemaVersion: 1, state: "closed", agentId, operationId: "close-1", stage: "stopped" };
  const { interactionProfile, projectId = "qa", workspaceId = "workspace-chat", sessionId } = agent;
  const projectionContext = { schemaVersion: 1, identity: { kind: "registered" },
    agent: { agentId, providerId: "claude", workspaceId },
    workspace: { workspaceId, projectId, rootPath: "/repo" }, project: { projectId, rootPath: "/repo" } };
  // Stopped, and dormant until woken; or restarting: stopped with its wake
  // granted, as by Update agents' one request.
  if (agent.state === "dormant" || agent.state === "restarting") {
    return { schemaVersion: 1, state: "transitioning", agentId, ...SLEEP, stage: "source_stopped",
      targetInteractionProfile: interactionProfile, targetExecutionProfile: { kind: "provider_default" },
      deferredTarget: agent.state === "dormant" ? { state: "waiting" }
        : { state: "requested", operationId: SLEEP.operationId, requestedAtMs: 1 },
      projectionContext };
  }
  const authority = interactionProfile === "native_cli"
    ? { interactionProfile, authority: { binding: { agentId, sessionId, runtimeKindId: "runtime.hmux" },
      runtimeWorkspaceId: workspaceId } }
    : { interactionProfile, binding: { ...binding, agentId } };
  return { schemaVersion: 1, state: "stable",
    receipt: { schemaVersion: 1, agentId, selectionRevision: 1, providerId: "claude",
      executionProfile: { kind: "provider_default" }, permissionMode: "skip_permissions",
      providerConversationRef: null, launchIdempotencyKey: null, authority },
    projectionContext };
}

/** A Run record as `agent_spawn.list` lists it. */
export function runOf({ agentId, name, projectId = "qa", workspaceId = "workspace-chat", operationId, ...rest }) {
  return { agentId, operationId: operationId ?? `op-${agentId}`, name, providerId: "claude", workspaceId, projectId,
    launchState: "succeeded", createdAtMs: 1, updatedAtMs: 1, ...rest };
}

/** `projects.list` for `names` (project ID → name), as the backend's
 * project records answer it. */
export function projectsOf(names) {
  const identity = (prefix, id) => `${prefix}_${Buffer.from(id).toString("hex").padEnd(32, "0").slice(0, 32)}`;
  return { schemaVersion: 1, complete: true, projects: Object.keys(names).sort().map((id) =>
    ({ id, displayName: names[id], rootId: identity("root", id), repositoryId: identity("repo", id) })) };
}

/** The backend's row of the live Session `sessionId`, with the Chat runtime
 * that runs there, if any, as `sessions.show` answers it. */
export function sessionRow(sessionId, workspaceId, chatAgentId) {
  return hmuxSession(1, { session_id: sessionId, workspace_id: workspaceId, provider_id: "claude",
    ...(chatAgentId ? { chatRuntime: {
      agentId: chatAgentId, interactionSessionId: "claude-chat-conversation", lifecycle: "running",
      activity: "waiting", attention: "none", timelineEpoch: "timeline-1", turnCompletedSequence: "1",
      executionProfile: { kind: "provider_default" } } } : {}) });
}

export function refusal(code) {
  return new BackendTransportError("backend_transport_remote_error", { details: { code, disposition: "terminal" } });
}

/** Appends a row to the conversation's timeline of `f` (sendBackend), as the
 * backend records it. */
export function appendTimelineRow(f, item) {
  const sequence = f.timeline.rows.length + 1;
  f.timeline.rows.push({ cursor: { epoch: "timeline-1", sequence },
    item: { itemId: `item-${sequence}`, providerMessageId: null, createdAtMs: sequence, ...item } });
}

/** A provider's word on a prompt it was handed: started, waiting or canceled. */
export const promptState = (clientMessageId, turnId, state) => ({ turnId, clientMessageId,
  body: { type: "provider_evidence", namespace: "provider.claude", kind: "prompt_state", value: { state } } });

/** A turn's end as a provider's bridge records it: named by the turn's own
 * prompt, without a turn ID. */
export const turnEnded = (prompt, state) =>
  ({ turnId: null, clientMessageId: prompt, body: { type: "lifecycle", state, detail: null } });

/** One page of `timeline` as agent_conversation.read answers `body`: a tail
 * read ends at the newest row, an after read pages the rows past its cursor. */
function timelinePage({ rows, activeTurn }, { direction, cursor, limit }) {
  const selected = direction === "after" ? rows.filter((row) => row.cursor.sequence > cursor.sequence)
    : rows.slice(-limit);
  const page = selected.slice(0, limit);
  return { rows: page, activeTurn, hasMore: selected.length > page.length,
    finalCursor: rows.at(-1)?.cursor ?? { epoch: "timeline-1", sequence: 0 } };
}

/** An answer to a start or a steer that the backend records with `receipt`
 * (its state and provider receipt) under the message's ID, then refuses
 * with `code`. */
export function recordedRefusal(code, receipt) {
  return { recordedRefusal: { code, receipt } };
}

/** A provider without a mid-turn channel, on a backend that records the
 * steer as failed, then refuses it. */
export const STEER_REFUSED = recordedRefusal("agent_conversation_steer_unsupported",
  { state: "failed", providerReceipt: { errorCode: "steer_unsupported", errorDetail: "no mid-turn input" } });

/**
 * A backend whose Chat agent is `agent-chat`, and whose Chat runtime runs in
 * Session `claude-chat-relay`. `agents` adds Agents by how they run now (see
 * runtimeOf), `runs` lists Run records, `projects` names the projects by ID
 * (none by default) and `owners` names the Agents bound to each Session; a
 * wake at a dormant Agent's SLEEP makes it run again.
 * `answers` overrides what an operation returns (a value, or an Error to
 * throw). Like the store, it keeps every input it recorded by message ID
 * (`inputs`): a started or steered message keeps its turn effect even when
 * the provider refused it, so that ID cannot be queued again, and
 * inspect_input reads what became of an ID. `timeline` holds the
 * conversation's rows and running turn; a started turn becomes the running one.
 * `sessions.list` shows the Sessions it is asked for first, but those in
 * `gone`, whose programs ended, only as exited. `capabilities` adds to what
 * the profile expects. With `delivers` it has `agent_conversation.deliver_input`, which steers or
 * starts a turn, queues while `queues` names the ID's suffix ("" or
 * "-queued"), and looks up input it has; without, it is an older backend.
 * With `providerGone` it answers queued input as `relaunching`, as a backend
 * whose Chat provider isn't running does.
 */
export function sendBackend({
  agents = {}, runs = [], projects = {}, owners = {}, answers = {}, timeline = { rows: [], activeTurn: null },
  gone = [], capabilities = [], delivers = false, queues, providerGone = false,
} = {}) {
  const running = { "agent-chat": { interactionProfile: "structured_protocol" }, ...agents };
  const requests = [];
  const inputs = new Map();
  const record = (kind, receipt) => {
    inputs.set(receipt.intent.clientMessageId, { kind, receipt });
    return { receipt };
  };
  const accepted = (request) => record("turn", { intent: request.body, state: "accepted" });
  const started = (request) => {
    timeline.activeTurn = { turnId: request.body.turnId, clientMessageId: request.body.clientMessageId };
    return accepted(request);
  };
  const deliver = ({ body }) => {
    const keep = (kind, state, intent = {}) => {
      record(kind, { intent: { ...body, runtime: binding.runtime, ...intent }, state });
    };
    const kept = () => inputs.get(`${body.clientMessageId}-queued`) ?? inputs.get(body.clientMessageId);
    if (!kept()) {
      if (queues !== undefined) keep("queued", "queued", { clientMessageId: `${body.clientMessageId}${queues}` });
      else if (timeline.activeTurn) keep("turn", "accepted", { turnId: timeline.activeTurn.turnId });
      else {
        timeline.activeTurn = { turnId: body.turnId, clientMessageId: body.clientMessageId };
        keep("turn", "accepted");
      }
    }
    const input = kept();
    if (input.receipt.intent.input !== body.input) return refusal("agent_conversation_conflict");
    return { schemaVersion: 1, input, delivery: input.kind === "queued" ? (providerGone ? "relaunching" : "queued")
      : input.receipt.intent.turnId === body.turnId ? "started" : "steered" };
  };
  const defaults = {
    // As the backend lists them: Runs the selector names, if any, after the
    // cursor, in operation ID order, 64 a page.
    "agent_spawn.list": ({ body: { selector, after } }) => {
      const listed = runs.filter((entry) => (selector === undefined ||
          [entry.agentId, entry.operationId].includes(selector) ||
          [entry.name, entry.givenName].some((name) => name && agentNameKey(name) === agentNameKey(selector))) &&
          (after === undefined || entry.operationId > after))
        .sort((left, right) => (left.operationId < right.operationId ? -1 : 1));
      const page = listed.slice(0, 64);
      return { schemaVersion: 1, runs: page, nextCursor: listed.length > 64 ? page.at(-1).operationId : null };
    },
    "projects.list": () => projectsOf(projects),
    "agent_runtime.projection.inspect": (request) => runtimeOf(request.body.agentId, running[request.body.agentId]),
    "agent_runtime.wake": ({ body: { agentId, operationId, expectedJournalRevision, message } }) => {
      const agent = running[agentId];
      // A message finds the agent that another one woke from the same stop.
      if (message && agent && agent.state === undefined && operationId === SLEEP.operationId) return runtimeOf(agentId, agent);
      if (agent?.state !== "dormant" || operationId !== SLEEP.operationId ||
          expectedJournalRevision !== SLEEP.journalRevision) return refusal("agent_runtime_transition_conflict");
      running[agentId] = { ...agent, state: undefined };
      return runtimeOf(agentId, running[agentId]);
    },
    [NATIVE_SESSION_RESOLVE]: (request) => ({ schemaVersion: 1, sessionId: request.body.sessionId, complete: true,
      agents: (owners[request.body.sessionId] ?? []).map((agentId) =>
        ({ agentId, workspaceId: "workspace-chat", bindingGeneration: 1 })) }),
    [SHOW]: (request) => ({ schemaVersion: 1, session: sessionRow(request.body.sessionId,
      request.body.workspaceId ?? "workspace-chat",
      request.body.sessionId === "claude-chat-relay" ? "agent-chat" : undefined) }),
    "sessions.list": ({ body: { prioritized = [] } }) => ({ schemaVersion: 1, complete: true,
      sessions: prioritized.map(({ sessionId, workspaceId }) => ({ ...sessionRow(sessionId, workspaceId),
        ...(gone.includes(sessionId) ? { health: "exited", lifecycle: "exited", manifestLifecycle: "exited",
          effectiveLifecycle: "exited" } : {}) })) }),
    "agent_conversation.inspect": (request) => ({ schemaVersion: 1, binding: { ...binding, agentId: request.body.agentId } }),
    "agent_conversation.inspect_input": (request) =>
      ({ schemaVersion: 1, input: inputs.get(request.body.clientMessageId) ?? null }),
    "agent_conversation.read": (request) =>
      ({ schemaVersion: 1, read: { type: "page", page: timelinePage(timeline, request.body) } }),
    "agent_conversation.start_turn": started,
    "agent_conversation.steer_turn": accepted,
    "agent_conversation.enqueue_turn": (request) => inputs.get(request.body.clientMessageId)?.kind === "turn"
      ? refusal("agent_conversation_conflict")
      : record("queued", { intent: request.body, state: "queued" }),
    "agent_conversation.deliver_input": deliver,
  };
  return {
    requests, inputs, timeline,
    operations: () => requests.map((request) => request.operation),
    writes: () => requests.filter((request) => /_turn$|\.deliver_input$/.test(request.operation)),
    backend: { profile: { id: "local", transport: { kind: "local" },
      expected: { capabilities: [SHOW, NATIVE_SESSION_RESOLVE, "sessions.list", LISTS_ASKED_FIRST, ...capabilities, ...(delivers ? [DELIVER_INPUT_CAPABILITY] : [])] } },
      transportOptions: {} },
    requestBackend: async (_profile, request) => {
      requests.push(request);
      const answer = answers[request.operation] ?? defaults[request.operation];
      if (answer?.recordedRefusal) {
        record("turn", { intent: request.body, ...answer.recordedRefusal.receipt });
        throw refusal(answer.recordedRefusal.code);
      }
      const result = typeof answer === "function" ? answer(request) : answer;
      if (result instanceof Error) throw result;
      return { result };
    },
  };
}

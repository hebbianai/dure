import { randomUUID } from "node:crypto";
import { collectAgentRuntimeCommand } from "./agent-runtime-command.mjs";
import { runBoundedCommand } from "./bounded-command.mjs";
import { agentRuntimeRepairTarget, agentRuntimeWakeTarget } from "./contracts/agent-runtime.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { validSpawnParent } from "./contracts/spawn-parent.mjs";
import { exactKeys } from "./contracts/wire-validation.mjs";
import { readSourceSession } from "./managed-rehost-source-host.mjs";
import { sessionAgentIds } from "./run-agent-selection.mjs";

export const CONVERSATION_RESOLVE_CAPABILITY = "agent_runtime.conversation.resolve.v1";
const SESSIONS_SCHEMA = "hmux-conversation-sessions-v1";
const NATIVE_QUERY_TIMEOUT_MS = 15_000;

const sessionKey = ({ sessionId, workspaceId }) => `${workspaceId}\0${sessionId}`;
const agentList = ({ agents, complete } = {}, keys, valid) => typeof complete === "boolean" && Array.isArray(agents) &&
  agents.every((agent) => exactKeys(agent, keys) && isDureDomainIdV1(agent.agentId) && valid(agent));

/** What the backend recorded: the Agents whose conversation is exactly this
 * one, or null when it cannot say. With `folder`, a project ID and optionally a
 * worktree of it, also the `unrecorded` Agents, whose conversation it never
 * learned, each with its session and whether it worked there. */
async function recordedAgents({ providerId, conversationId, folder, backend, requestBackend }) {
  if (!backend.profile.expected?.capabilities?.includes(CONVERSATION_RESOLVE_CAPABILITY)) return null;
  let response;
  try {
    response = await requestBackend(backend.profile, {
      requestId: randomUUID(), operation: CONVERSATION_RESOLVE_CAPABILITY,
      requiredCapabilities: [CONVERSATION_RESOLVE_CAPABILITY],
      body: { schemaVersion: 1, providerId, providerConversationRef: conversationId, ...(folder ? { folder } : {}) },
    }, backend.transportOptions);
  } catch (error) {
    if (error?.code === "backend_transport_capability_missing") return null;
    throw error;
  }
  const found = response.result ?? {};
  if (found.schemaVersion !== 1 ||
      !agentList(found, ["agentId", "session", "ended"], (agent) => typeof agent.ended === "boolean" &&
        (agent.session === null || validSpawnParent(agent.session))) ||
      (folder && !agentList(found.unrecorded, ["agentId", "session", "inFolder"], (agent) =>
        typeof agent.inFolder === "boolean" && validSpawnParent(agent.session)))) {
    throw Object.assign(new Error("The backend returned an invalid conversation lookup."), { code: "runs_response_invalid" });
  }
  return found;
}

/** Each session of the provider on this computer, with its `health` and
 * whether it runs, or last ran, `this` conversation, `another` one or an
 * `unknown` one. Null when Hmux here cannot say, or the backend is elsewhere. */
async function localSessions({ providerId, conversationId, backend, native: { command, run = runBoundedCommand },
  timeoutMs = NATIVE_QUERY_TIMEOUT_MS }) {
  if (!command || backend.profile.transport?.kind !== "local") return null;
  const response = await run([command, "--json", "session", "conversation", conversationId, "--provider", providerId],
    { timeoutMs, maxCaptureBytes: 8 * 1024 * 1024 });
  if (response?.kind !== "success") return null;
  try {
    const answer = JSON.parse(response.stdout);
    return answer?.schema === SESSIONS_SCHEMA && answer.complete === true && Array.isArray(answer.sessions)
      ? new Map(answer.sessions.map((session) => [sessionKey(session), session])) : null;
  } catch {
    return null;
  }
}

const runs = (session) => session?.health === "healthy";

/** The backend's observation of one Agent's runtime now. */
async function observeAgent(agentId, { backend, requestBackend }) {
  const observed = await collectAgentRuntimeCommand({ args: ["get", agentId], resolveBackend: async () => backend, requestBackend });
  if (!observed.ok) throw Object.assign(new Error(observed.error.message), { code: observed.error.code });
  return observed.result;
}

const terminalOf = ({ state, receipt }) =>
  state === "stable" && receipt.authority?.interactionProfile === "native_cli" ? receipt.authority.authority : undefined;

// A removed Agent, or one that moved into Chat, left its binding behind.
const leftBehind = (observation, sessionId) => observation.state === "stable"
  ? terminalOf(observation)?.binding.sessionId !== sessionId : observation.closedBy === "agent_removal";

/** The sessions here that run the conversation now, and whether Hmux on this
 * computer, if it is the one to ask, said so. */
export async function runningSessions(scope) {
  const sessions = await localSessions(scope);
  return { running: [...sessions?.values() ?? []].filter((session) => session.conversation === "this" && runs(session))
    .map(({ sessionId }) => ({ sessionId, agentIds: [] })),
  hmuxAnswered: sessions !== null || scope.backend.profile.transport?.kind !== "local" };
}

/** Who has a conversation, or null when the backend cannot say. The backend
 * records it when something asks an Agent's Host, so it may know none or an
 * older one; a session's own word, from Hmux on this computer, goes first.
 * `agents` are the Agents that have it and weren't removed, `complete` whether
 * that is all of them, and `recorded` those the backend knows. `running` are the sessions that run it now, each with
 * the terminal Agents bound to it. `hmuxAnswered` is false when Hmux on this
 * computer should know and didn't say.
 *
 * Nobody can answer for an Agent whose conversation nothing recorded and whose
 * session doesn't say, such as one lost in a reboot. `mayHaveIt(folder)` names
 * those that worked `here`, in that folder, and don't visibly run, and counts
 * the `others`; `mayBe(agentId)` says whether one Agent is such. */
export async function conversationHolders({ providerId, conversationId, backend, requestBackend, native }) {
  const recorded = await recordedAgents({ providerId, conversationId, backend, requestBackend });
  if (!recorded) return null;
  const sessions = await localSessions({ providerId, conversationId, backend, native });
  const said = (session) => session && sessions?.get(sessionKey(session));
  const agents = new Set(recorded.agents.filter(({ session }) => said(session)?.conversation !== "another")
    .map(({ agentId }) => agentId));
  const observe = (agentId) => observeAgent(agentId, { backend, requestBackend });
  const running = [];
  for (const session of sessions?.values() ?? []) {
    if (session.conversation !== "this") continue;
    const owners = [];
    for (const agentId of await sessionAgentIds({ sessionId: session.sessionId, backend, requestBackend }) ?? []) {
      if (agents.has(agentId) || !leftBehind(await observe(agentId), session.sessionId)) owners.push(agentId);
    }
    for (const agentId of owners) agents.add(agentId);
    if (runs(session)) running.push({ sessionId: session.sessionId, agentIds: owners });
  }
  const unanswered = (session) => (said(session)?.conversation ?? "unknown") === "unknown";
  const mayHaveIt = async (folder) => {
    const { unrecorded } = await recordedAgents({ providerId, conversationId, folder, backend, requestBackend });
    const unknown = unrecorded.agents.filter(({ session }) => unanswered(session));
    const here = unknown.filter(({ session, inFolder }) => inFolder && !runs(said(session))).map(({ agentId }) => agentId);
    return { here, others: unknown.length - here.length };
  };
  const mayBe = async (agentId) => {
    const observation = await observe(agentId);
    const terminal = terminalOf(observation);
    const session = terminal && { sessionId: terminal.binding.sessionId, workspaceId: terminal.runtimeWorkspaceId };
    return session !== undefined && observation.receipt.providerId === providerId && !observation.receipt.providerConversationRef &&
      unanswered(session) && !runs(said(session));
  };
  return { agents: [...agents], complete: recorded.complete, recorded: recorded.agents.map(({ agentId }) => agentId), running, mayHaveIt, mayBe,
    hmuxAnswered: sessions !== null || backend.profile.transport?.kind !== "local" };
}

/** The ID of the one Agent that runs the conversation here now besides
 * `except`: the only Agent bound to the only healthy session that runs it,
 * leaving out the sessions `except` is bound to. Undefined when nothing here
 * establishes one: none or several run it, or the backend or Hmux here can't
 * say. A refusal by the conversation's writer claim names it (#2883, #2880). */
export async function agentRunningConversation({ except, ...scope }) {
  const found = await conversationHolders(scope);
  const [only, ...more] = (found?.running ?? []).filter(({ agentIds }) => !agentIds.includes(except));
  return only && more.length === 0 && only.agentIds.length === 1 ? only.agentIds[0] : undefined;
}

/** Each step of the look below: its caller holds a receipt for it. */
const EARLIER_HOLDERS_TIMEOUT_MS = 5_000;

/** The IDs of the Agents besides `except` that still have the conversation
 * and were not ended: what a new Agent that just started on it took over from
 * (#3249). A terminal Agent is one only by its session's own word, from Hmux
 * on this computer: the backend's record may be older than the conversation
 * the Agent works in now, and whoever is named here is offered its end. */
export async function earlierHolders({ except, requestBackend, ...rest }) {
  const scope = { ...rest, timeoutMs: EARLIER_HOLDERS_TIMEOUT_MS, requestBackend: (profile, request, options) =>
    requestBackend(profile, request, { ...options, deadlineMs: EARLIER_HOLDERS_TIMEOUT_MS }) };
  const [recorded, sessions] = await Promise.all([recordedAgents(scope), localSessions(scope)]);
  const others = (recorded?.agents ?? []).filter(({ agentId, ended }) => agentId !== except && !ended);
  const still = await Promise.all(others.map(async ({ agentId, session }) => {
    if (session) {
      const said = sessions?.get(sessionKey(session));
      return said?.conversation === "this" && !runs(said);
    }
    // A Chat, or an Agent at rest or whose change failed; none in the middle of one.
    const now = await observeAgent(agentId, scope).catch(() => undefined);
    return now?.state === "stable" || Boolean(agentRuntimeWakeTarget(now) ?? agentRuntimeRepairTarget(now));
  }));
  return others.filter((_, index) => still[index]).map(({ agentId }) => agentId);
}

/** How a session stands by its health in Hmux here; any other answer is unknown. */
const SESSION_STATES = { healthy: "running", exited: "ended", stale_transport: "ended" };

/** The one Agent other than `except` that the backend binds to `session`, the
 * exact session Hmux's writer claim named (#2958), leaving out bindings a
 * removed Agent or one that moved into Chat left behind; and how that session
 * stands here: `running`, `ended`, or `unknown` when Hmux here didn't say.
 * Undefined when nothing establishes one such Agent. */
export async function sessionHolder({ session, except, backend, requestBackend, native: { command, run } = {} }) {
  const owners = [];
  for (const agentId of await sessionAgentIds({ sessionId: session.sessionId, backend, requestBackend }) ?? []) {
    if (agentId === except) continue;
    if (!leftBehind(await observeAgent(agentId, { backend, requestBackend }), session.sessionId)) owners.push(agentId);
  }
  if (owners.length !== 1) return undefined;
  // Only Hmux on this computer says whether one of its sessions runs.
  const shown = command && backend.profile.transport?.kind === "local"
    ? await readSourceSession({ command, run, ...session }) : undefined;
  return { agentId: owners[0], ...session, state: shown === null ? "ended" : SESSION_STATES[shown?.health] ?? "unknown" };
}

/** The one running session here on `(providerId, conversationId)` besides any
 * owned by `except`, and the single Agent bound to it when one is established
 * (#3456). Used when a backend transition parked with a writer conflict, which
 * does not carry the conflicting session ID itself. */
export async function runningConversationHolder({ providerId, conversationId, except, backend, requestBackend, native }) {
  const sessions = await localSessions({ providerId, conversationId, backend, native: native ?? {} });
  const running = [];
  for (const session of sessions?.values() ?? []) {
    if (session.conversation !== "this" || !runs(session)) continue;
    const owners = [];
    for (const agentId of await sessionAgentIds({ sessionId: session.sessionId, backend, requestBackend }) ?? []) {
      if (!leftBehind(await observeAgent(agentId, { backend, requestBackend }), session.sessionId)) owners.push(agentId);
    }
    if (!owners.includes(except)) {
      running.push({ sessionId: session.sessionId, workspaceId: session.workspaceId, owners });
    }
  }
  if (running.length !== 1) return {};
  const [only] = running;
  const writer = { sessionId: only.sessionId, workspaceId: only.workspaceId };
  return only.owners.length === 1
    ? { writer, heldBy: { agentId: only.owners[0], ...writer, state: "running" } }
    : { writer };
}

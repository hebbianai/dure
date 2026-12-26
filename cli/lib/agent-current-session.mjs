import { collectAgentRuntimeCommand } from "./agent-runtime-command.mjs";
import { agentDisplayName, agentMayRunOn } from "./client-registry.mjs";
import { agentRuntimeTerminalSession } from "./contracts/agent-runtime.mjs";
import { chooseLiveAgent } from "./live-agent-choice.mjs";
import { inspectAgentRuntime, resolveRunAgent } from "./run-agent-selection.mjs";
import { shortIds } from "./short-id.mjs";

const AGENT_ID = /^agent-[A-Za-z0-9][A-Za-z0-9_-]{0,127}$/u;
const SUCCESSOR_LOOKUP_DEADLINE_MS = 10_000;

/** The Agent a `selector` names on `backend`, for a command that reaches it
 * where it runs now, by the app's list first when it has a `registry`
 * (chooseLiveAgent): `{ agent, observation, session }`, with the Session its
 * terminal runs in, which an account move or a restart changes (none for a
 * Chat agent, or one that runs in neither), or the selection's `{ error }`.
 * `unread` says that the Agent was chosen and its runtime could not be read. */
export async function locateAgent({ selector, retry, backend, requestBackend, registry, workspaceId, includeStopped,
  environment = process.env }) {
  const scope = { backend, requestBackend };
  const here = { state: registry?.state, clientPresentation: registry?.clientPresentation,
    agents: (registry?.agents ?? []).filter((listed) => agentMayRunOn(listed, backend)) };
  const choice = await chooseLiveAgent({ selector, registry: here, callerSessionId: environment.HMUX_SESSION_ID, retry,
    reaches: () => true, backendOf: () => backend, requestBackend, includeStopped });
  if (choice.error) return { error: choice.error };
  const { run, agent = run, error, ...resolved } = await resolveRunAgent({ selector: choice.agent?.id ?? selector, retry,
    registry: choice.agent ? here : { ...here, agents: [] }, workspaceId, ...scope, live: { environment, includeStopped } });
  if (error) return { error };
  const { observation, error: unread } = run ? await inspectAgentRuntime(scope, run.agentId) : resolved;
  return unread ? { error: unread, unread: true } : { agent, observation, session: agentRuntimeTerminalSession(observation) };
}

/** What the backend says of a local registry Agent whose registered Session
 * took no input. A restart or account switch replaces the Agent's Session in
 * the backend; the app-written registry follows only when a running app
 * re-projects that transition. Names select the registry record; the
 * backend's binding, not the registry, says where it runs now: `{ current }`,
 * the Session it binds the Agent to when that differs from the registry's;
 * `{ observation, backendProfileId, backend }`, its runtime view of the same
 * Agent when that names no other Session, and the backend that gave it; or `{ error }` when it could not be read. Null
 * for an Agent that never follows (not one of this computer's Hmux Sessions). */
export async function currentAgentSessionSuccessor({
  agent,
  resolveBackend,
  requestBackend,
  deadlineMs = SUCCESSOR_LOOKUP_DEADLINE_MS,
}) {
  const binding = agent?.runtimeBinding;
  if (
    typeof agent?.id !== "string" ||
    !AGENT_ID.test(agent.id) ||
    binding?.runtime !== "hmux_managed_v1" ||
    binding.source !== "local" ||
    binding.hostId !== "local"
  ) {
    return null;
  }
  let backend;
  const report = await collectAgentRuntimeCommand({
    args: ["get", agent.id],
    resolveBackend: async () => (backend = await resolveBackend()),
    deadlineMs,
    ...(requestBackend ? { requestBackend } : {}),
  });
  if (!report.ok) return { error: report.error };
  const current = agentRuntimeTerminalSession(report.result);
  if (current && report.result.receipt.agentId !== agent.id) return null;
  return current && (current.sessionId !== binding.sessionId || current.workspaceId !== binding.workspaceId)
    ? { current }
    : { observation: report.result, backendProfileId: report.backendProfileId, backend };
}

/** The note that a registry Agent now runs in the Session `current`, which
 * `doing` follows, by the beginnings that read and send take (#2924). */
export function successorNote(agent, current, doing) {
  // The Agent's ID too, which read and send take by its beginning as well.
  const show = shortIds([current.sessionId, current.workspaceId, agent.sessionId, agent.id].filter(Boolean));
  return `${agentDisplayName(agent)} now runs in Session ${show(current.sessionId)} ` +
    `(workspace ${show(current.workspaceId)}); the app's agent registry still lists ` +
    `${show(agent.sessionId)}. ${doing}\n`;
}

/** Read a registry Agent's screen. Only when its registered Session can no
 * longer be read does it ask the backend for the Agent's current Session; once
 * found, later reads (for example --follow) stay on that Session. */
export function agentScreenReader({ agent, capture, findSuccessor, onSuccessor }) {
  let successor = null;
  return async (signal) => {
    if (successor) return capture(successor, signal);
    try {
      return await capture(agent, signal);
    } catch (error) {
      if (typeof agent === "string" || error?.kind !== "nonzero") throw error;
      let found = null;
      try {
        found = (await findSuccessor(agent))?.current ?? null;
      } catch {
        // The registry Session's own failure stays the answer.
      }
      if (!found) throw error;
      const screen = await capture(found, signal);
      successor = found;
      onSuccessor?.(found);
      return screen;
    }
  };
}

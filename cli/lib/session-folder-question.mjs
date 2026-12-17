// The Agents of a listing that stand at their provider's question whether to
// trust the folder. The Host says only that such an Agent needs input; its
// Run's record names the question the backend read before the launch. So `dure
// ls` asks for the record of a row that needs input before its provider
// reported anything. Reading never answers the question.
import { collectAgentSpawnQuery } from "./agent-spawn-query.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { listRunRecords } from "./run-agent-selection.mjs";
import { recordedStartupGate } from "./run-startup-gate.mjs";
import { namingProjection } from "./session-naming.mjs";
import { sessionAgentState } from "./session-runtime-projection.mjs";

// Each row costs two requests; more rows than this stay `input_required`.
const MAX_ROWS = 16;

/** Whether this row may stand at its folder question: a live Agent that needs
 * input while its Host has only its process to go by. A provider runs no hook
 * before the answer, so a state it reported itself is a later one, such as an
 * ordinary question in its first turn. Antigravity's question is reported by
 * Dure the same way as a provider's own, so it can't be told apart here. */
function mayStandAtFolderQuestion(session) {
  const state = sessionAgentState(session);
  return session.liveness.state === "alive" && !session.chatRuntime &&
    state?.lifecycle === "running" && state.attention === "input_required" && !state.startupGate &&
    state.source === "process_lifecycle" && namingProjection(session).agents.length > 0;
}

async function readQuestion(scope, session) {
  const agent = namingProjection(session).agents.find((candidate) => candidate.id);
  if (!agent) return null;
  const { page } = await listRunRecords({ ...scope, selector: agent.id });
  const run = page?.runs.find((candidate) => candidate.agentId === agent.id);
  if (!run) return null;
  const { receipt } = await collectAgentSpawnQuery({ action: "status", operationId: run.operationId, ...scope });
  return recordedStartupGate(receipt) === "workspace_trust"
    ? { agentId: agent.id, name: agent.displayName ?? agent.name ?? run.name } : null;
}

/** `sessions`, each with the Agent that stands at its folder question
 * (`folderQuestion`: {agentId, name}), or null. A backend that cannot say
 * leaves a row null, and it still reads `input_required`. */
export async function attachFolderQuestions(sessions, backend, {
  requestBackend = performBackendProfileRequest, deadlineMs, signal,
} = {}) {
  const asked = new Set(backend?.profile && !backend.error
    ? sessions.filter(mayStandAtFolderQuestion).slice(0, MAX_ROWS) : []);
  const transportOptions = { ...backend?.transportOptions,
    ...(deadlineMs === undefined ? {} : { deadlineMs }), ...(signal ? { signal } : {}) };
  const scope = { backend: { ...backend, transportOptions }, requestBackend, ...(deadlineMs === undefined ? {} : { deadlineMs }) };
  return Promise.all(sessions.map(async (session) => ({
    ...session,
    folderQuestion: asked.has(session) ? await readQuestion(scope, session).catch(() => null) : null,
  })));
}

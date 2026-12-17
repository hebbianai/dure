// The Agents of a listing that stand at their provider's question whether to
// trust the folder. The Host says only that a dialog holds the terminal before
// the provider reported anything; the Run's record names the question that the
// backend read before it launched that very Session. So `dure ls` asks for the
// record of such a row. Reading never answers the question.
import { collectAgentSpawnQuery } from "./agent-spawn-query.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { listRunRecords } from "./run-agent-selection.mjs";
import { recordedStartupGate } from "./run-startup-gate.mjs";
import { namingProjection } from "./session-naming.mjs";
import { sameGeneration, sessionAgentState } from "./session-runtime-projection.mjs";

// Each row costs two requests; more rows than this stay `input_required`.
const MAX_ROWS = 16;

/** Whether this row may stand at its folder question. A provider runs no hook
 * before the answer, so a state it reported itself is a later one. */
function mayStandAtFolderQuestion(session) {
  const state = sessionAgentState(session);
  return session.liveness.state === "alive" && !session.chatRuntime && state?.attention === "input_required" &&
    state.source === "process_lifecycle" && state.inputReason === "terminal_dialog";
}

/** Whether the Run launched this very Session. After a restart or an account
 * switch the record still names the question of the Session it launched. */
function launched(receipt, session) {
  const launch = receipt?.completed.find((stage) => stage.stage === "runtime_launch")?.evidence.session;
  return Boolean(launch && session.runtime?.generation) && launch.sessionId === session.sessionId &&
    launch.workspaceId === session.workspaceId && sameGeneration(launch, session.runtime.generation);
}

async function readQuestion(backend, requestBackend, deadlineMs, session) {
  const agent = namingProjection(session).agents.find((candidate) => candidate.id);
  if (!agent) return null;
  const until = Date.now() + deadlineMs;
  const scope = () => {
    const left = Math.max(1, until - Date.now());
    return { requestBackend, deadlineMs: left, backend: { ...backend, transportOptions: { ...backend.transportOptions, deadlineMs: left } } };
  };
  const { page } = await listRunRecords({ ...scope(), selector: agent.id });
  const run = page?.runs.find((candidate) => candidate.agentId === agent.id);
  if (!run) return null;
  const { receipt } = await collectAgentSpawnQuery({ action: "status", operationId: run.operationId, ...scope() });
  return recordedStartupGate(receipt) === "workspace_trust" && launched(receipt, session)
    ? { agentId: agent.id, name: agent.displayName ?? agent.name ?? run.name, backendProfileId: backend.profile.id } : null;
}

/** `sessions`, each with the Agent that stands at its folder question
 * (`folderQuestion`: {agentId, name, backendProfileId}), or null. A backend
 * that cannot say leaves a row null, and so does one reached over SSH, where
 * each request starts its own ssh process; the row still reads
 * `input_required`. */
export async function attachFolderQuestions(sessions, backend, {
  requestBackend = performBackendProfileRequest, deadlineMs, signal,
}) {
  const asked = new Set(backend?.profile?.transport?.kind === "local" && !backend.error
    ? sessions.filter(mayStandAtFolderQuestion).slice(0, MAX_ROWS) : []);
  const asking = { ...backend, transportOptions: { ...backend?.transportOptions, ...(signal ? { signal } : {}) } };
  return Promise.all(sessions.map(async (session) => ({
    ...session,
    folderQuestion: asked.has(session) ? await readQuestion(asking, requestBackend, deadlineMs, session).catch(() => null) : null,
  })));
}

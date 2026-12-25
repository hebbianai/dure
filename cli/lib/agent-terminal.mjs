// The terminal Session a word means now (#4028), for commands that reach an
// Agent there: send-keys and enter write to it, inspect shows it.
import { currentAgentSessionSuccessor, locateAgent } from "./agent-current-session.mjs";
import { listedAgentBackend } from "./backend-query-context.mjs";
import { CAPABILITY_MISSING } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { agentDisplayName, agentPlacement, backendProfileId, placedOnHostOnly } from "./client-registry.mjs";
import { chooseLiveAgent } from "./live-agent-choice.mjs";
import { ambiguousSelectionText, runtimeStateLabel } from "./run-agent-selection.mjs";
import { sessionCensus, sessionPairOptions, wholeSessionPair } from "./session-pair.mjs";
import { wholeSessionId } from "./short-id.mjs";

const failed = (code, message) => ({ failure: { code, message } });

/** The terminal Session `name` means where the app's list has no running
 * Agent of that name: `{ agentId, session }` for the Agent its backend finds
 * by it, wherever an account move or a restart put it, or `{ failure }`, a
 * code and message. Anything else may be a Session ID, whole or its beginning:
 * `{ session }`, with `notAgent` where the backend couldn't say. A whole
 * generated Session ID asks no backend. `list` reads the Sessions. */
export async function unlistedTerminal(name, { registry, retry, resolveBackend, list = sessionCensus,
  requestBackend = performBackendProfileRequest }) {
  const asSession = async (notAgent) => {
    const { error, ...session } = await wholeSessionPair({ sessionId: name, alone: true, registry, list });
    return error ? failed("target_not_unique", error.message) : { session, notAgent };
  };
  if (wholeSessionId(name)) return { session: { sessionId: name } };
  const backend = await resolveBackend(name);
  if (!backend?.profile || backend.error) return asSession();
  const { agent, observation, session, error } = await locateAgent({ selector: name, backend, requestBackend, retry })
    .catch((caught) => ({ error: caught }));
  if (error?.candidates) return failed("target_not_unique", ambiguousSelectionText(error));
  if (error?.code === "run_not_found" || CAPABILITY_MISSING.has(error?.code)) return asSession();
  if (error) return asSession(`Could not ask the backend where ${name} runs (${error.code ?? "request_failed"}).`);
  if (session) return { agentId: agent.agentId, session };
  return failed("unsupported_target",
    `${agent.name ?? agent.agentId} runs in no terminal on this backend (${runtimeStateLabel(observation)}).`);
}

/** The Session a listed terminal Agent runs in now: where its backend binds
 * it, or, where that can't be read or isn't followed, where the list does. */
export async function listedTerminal(agent, { resolveBackend = listedAgentBackend, requestBackend, deadlineMs }) {
  const moved = await currentAgentSessionSuccessor({ agent, resolveBackend: () => resolveBackend(agent), requestBackend,
    ...(deadlineMs === undefined ? {} : { deadlineMs }) }).catch(() => null);
  const { sessionId, workspaceId } = moved?.current ?? agent.runtimeBinding ?? {};
  return sessionId && workspaceId ? { sessionId, workspaceId } : null;
}

/** The options of a Session query with its Session made whole: for `dure
 * inspect <word>` without --workspace, the one an Agent of that name or ID
 * runs in now. A word that names no Agent stays a Session's. `fail` refuses. */
export async function sessionQueryTarget(opts, context) {
  return sessionPairOptions("sessions", await inspectedSession(opts, context), () => context, context.fail);
}

async function inspectedSession(opts, { registry, backend, fail, resolveBackend = listedAgentBackend, requestBackend }) {
  const [action, word] = opts.rest;
  if (action !== "show" || opts.workspace !== undefined || wholeSessionId(word)) return opts;
  const on = opts.backendSpecified ? ["--backend", backend.profile?.id ?? opts.backend] : [];
  const retry = (agentId) => ["inspect", agentId, ...on];
  const asked = backend ? async () => backend : resolveBackend;
  const { agent, error } = backend ? {} : await chooseLiveAgent({ selector: word, registry, retry,
    callerSessionId: process.env.HMUX_SESSION_ID, backendOf: resolveBackend, requestBackend });
  if (error) return fail(ambiguousSelectionText(error));
  if (agent && agentPlacement(agent) !== undefined && agentPlacement(agent) !== backendProfileId()) {
    return fail(placedOnHostOnly(agent) ? `${agentDisplayName(agent)} runs on a server. Select its backend with --backend.`
      : `${agentDisplayName(agent)} runs on another backend: dure inspect ${agent.id} --backend ${agentPlacement(agent)}`);
  }
  const listed = agent && await listedTerminal(agent, { resolveBackend, requestBackend });
  const found = listed ? { session: listed } : await unlistedTerminal(agent?.id ?? word, { registry, retry,
    resolveBackend: asked, requestBackend, list: (keep) => sessionCensus(keep, { backend }) });
  if (found.failure) return fail(found.failure.message);
  const { sessionId, workspaceId } = found.session;
  return { ...opts, rest: [action, sessionId], workspace: workspaceId };
}

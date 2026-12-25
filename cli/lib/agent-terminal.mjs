// The terminal Session a word means now (#4028), for commands that reach an
// Agent there: send-keys and enter write to it, inspect shows it.
import { currentAgentSessionSuccessor, locateAgent } from "./agent-current-session.mjs";
import { listedAgentBackend, requestWithin } from "./backend-query-context.mjs";
import { CAPABILITY_MISSING } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { agentDisplayName, agentPlacement, backendProfileId, placedOnHostOnly } from "./client-registry.mjs";
import { chooseLiveAgent } from "./live-agent-choice.mjs";
import { CommandExit } from "./process-exit.mjs";
import { ambiguousSelectionText, runtimeStateLabel } from "./run-agent-selection.mjs";
import { sessionCensus, sessionPairOptions, wholeSessionPair } from "./session-pair.mjs";
import { DEFAULT_SESSION_QUERY_DEADLINE_MS, errorReport } from "./session-query.mjs";
import { shortForm, wholeSessionId } from "./short-id.mjs";

const failed = (code, message) => ({ failure: { code, message } });

/** The terminal Session `name` means where the app's list has no running
 * Agent of that name: `{ agentId, session }` for the Agent its backend finds
 * by it, wherever an account move or a restart put it, or `{ failure }`, a
 * code and message. Anything else may be a Session ID, whole or its beginning:
 * `{ session }`, with `notAgent` where the backend couldn't say. A whole
 * generated Session ID asks no backend. `list` reads the Sessions. `listed` is
 * the app's list where it wasn't asked yet. */
export async function unlistedTerminal(name, { registry, listed, retry, resolveBackend, list = sessionCensus,
  requestBackend = performBackendProfileRequest }) {
  const asSession = async (notAgent) => {
    const { error, ...session } = await wholeSessionPair({ sessionId: name, alone: true, registry, list });
    return error ? failed("target_not_unique", error.message) : { session, notAgent };
  };
  if (wholeSessionId(name)) return { session: { sessionId: name } };
  const backend = await resolveBackend(name);
  if (!backend?.profile || backend.error) return asSession();
  const { agent, observation, session, error } = await locateAgent({ selector: name, backend, requestBackend, registry: listed, retry })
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
  const { deadlineMs = DEFAULT_SESSION_QUERY_DEADLINE_MS } = context;
  const refuse = (message, code) => {
    if (!opts.json) return context.fail(message, 2);
    process.stdout.write(`${JSON.stringify(errorReport("show", code, Date.now(), 0, { deadlineMs }, { message }))}\n`);
    throw new CommandExit(2);
  };
  const target = await inspectedSession(opts, { ...context, refuse,
    requestBackend: requestWithin({ deadlineMs }, context.requestBackend) });
  return sessionPairOptions("sessions", target, () => context, context.fail);
}

async function inspectedSession(opts, { registry, backend, refuse, resolveBackend = listedAgentBackend, requestBackend }) {
  const [action, word] = opts.rest;
  if (action !== "show" || opts.workspace !== undefined || wholeSessionId(word)) return opts;
  const on = opts.backendSpecified ? ["--backend", backend.profile?.id ?? opts.backend] : [];
  const retry = (agentId) => ["inspect", agentId, ...on];
  const asked = backend ? async () => backend : resolveBackend;
  const list = (keep) => sessionCensus(keep, { backend, requestBackend });
  const { agent, error } = backend ? {} : await chooseLiveAgent({ selector: word, registry, retry,
    callerSessionId: process.env.HMUX_SESSION_ID, backendOf: resolveBackend, requestBackend });
  if (error) return refuse(ambiguousSelectionText(error), "target_not_unique");
  if (agent && agentPlacement(agent) !== undefined && agentPlacement(agent) !== backendProfileId()) {
    return refuse(placedOnHostOnly(agent) ? `${agentDisplayName(agent)} runs on a server. Select its backend with --backend.`
      : `${agentDisplayName(agent)} runs on another backend: dure inspect ${agent.id} --backend ${agentPlacement(agent)}`, "unsupported_target");
  }
  const listed = agent && await listedTerminal(agent, { resolveBackend, requestBackend });
  const found = listed ? { session: listed } : await unlistedTerminal(agent?.id ?? word, { registry, retry,
    listed: backend ? registry : undefined, resolveBackend: asked, requestBackend, list });
  if (found.failure) {
    // The Session of an Agent that ended is still there to look at by its ID.
    const ended = found.failure.code === "unsupported_target" && shortForm(word)
      ? await wholeSessionPair({ sessionId: word, alone: true, registry, list }) : {};
    if (ended.workspaceId === undefined) return refuse(found.failure.message, found.failure.code);
    return { ...opts, rest: [action, ended.sessionId], workspace: ended.workspaceId };
  }
  const { sessionId, workspaceId } = found.session;
  return { ...opts, rest: [action, sessionId], workspace: workspaceId };
}

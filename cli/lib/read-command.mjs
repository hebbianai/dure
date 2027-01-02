import { collectBackendAgentTranscript, formatBackendAgentTranscript } from "./agent-transcript-command.mjs";
import { locateAgent } from "./agent-current-session.mjs";
import { requestWithin } from "./backend-query-context.mjs";
import { agentRuntimeChatBinding } from "./contracts/agent-runtime.mjs";
import { ambiguousSelectionText } from "./run-agent-selection.mjs";
import { SessionCaptureError } from "./local-session-read.mjs";
import { sessionCensus, wholeSessionPair } from "./session-pair.mjs";
import { idBeginning, wholeSessionId } from "./short-id.mjs";
import { collectSessionRead, formatSessionRead, sessionReadExitCode } from "./session-read.mjs";

export const READ_HELP = `dure read — observe a terminal screen or Chat conversation

Usage:
  dure read <agent-or-session> [-n N] [--workspace ID] [--deadline-ms N] [--redact [--project ID] | --json]
  dure read <session-id> --workspace ID --backend ID [-n N] [--redact [--project ID] | --json]
  dure read <agent-or-session> --follow [-n N] [--redact [--project ID]]

For Chat agents, including Cloud, read returns the same transcript as dure transcript.
Use -n for the latest N entries and --json for the structured transcript. A Run name or
Agent ID also works without the app, with --backend ID to select a different backend.
For a terminal, --json returns one snapshot with lines (an array of strings) and sequenceThrough.
Local reads preserve Hmux's receipt (ok, sessionName, sequenceThrough, lines), and
current Hmux adds the screen's rows, columns and alternateScreen.
sessionName is null for an unnamed managed session; this does not indicate a read failure.
A blank screen prints nothing on stdout and a note on stderr. Full-screen agents such
as Codex can draw nothing while their pane is very short.
Backend reads return the dure.sessions.read envelope, including exact sessionId and workspaceId.
--follow redraws text and cannot be combined with --json.
Reads do not send input, start a session or change focus. Use --workspace to disambiguate exact session IDs. An Agent pane's ID selects that Agent, mounted or not.`;

export function backendScreenReader(backend, sessionId, opts) {
  return async (signal) => {
    const report = await collectSessionRead({
      backend,
      deadlineMs:
        opts.deadlineMs === undefined ? undefined : Number(opts.deadlineMs),
      lines: Math.min(512, Math.max(1, opts.lines || 20)),
      sessionId,
      signal,
      workspaceId: opts.workspace,
    });
    if (opts.json) {
      process.exitCode = sessionReadExitCode(report);
      return { text: JSON.stringify(report), notice: "" };
    }
    if (sessionReadExitCode(report) !== 0) {
      throw new SessionCaptureError("failed", formatSessionRead(report));
    }
    return { text: formatSessionRead(report), notice: "" };
  };
}

/** Read and follow one conversation. A name is resolved just once, so
 * a later Run with the same name cannot take over a follow. */
export function conversationReader({ query, agent, opts, backend, loadRegistry, requestBackend, onProject }) {
  const profile = agent?.interactionProfile;
  let identity = agent
    ? { agentId: agent.id, expectedInteractionSessionId: profile?.interactionSessionId }
    : { selector: query, registry: loadRegistry(), workspaceId: opts.workspace, short: !opts.json };
  return async (signal) => {
    const transcript = await collectBackendAgentTranscript({
      ...identity, backend, requestBackend, signal, onProject,
      deadlineMs: opts.deadlineMs === undefined ? undefined : Number(opts.deadlineMs),
      entryLimit: opts.all ? null : opts.lines || 20,
    });
    identity = { agentId: transcript.binding.agentId, expectedInteractionSessionId: transcript.binding.interactionSessionId };
    return {
      text: formatBackendAgentTranscript(transcript, {
        json: opts.json,
        backendId: backend?.profile?.id,
      }),
      notice: "",
    };
  };
}

/** Read and follow what `query` names where the app's list has no running
 * Agent of that name: the Agent its backend finds by it (locateAgent), a
 * terminal through `readSession(session)` in the Session it runs in now, any
 * other through its conversation. What names no Agent may name a Session, and
 * so may an ID while the backend can't say whose it is, or whose Agent has no
 * conversation: `findSession(signal)` makes it whole (wholeSessionPair). One
 * outside the list is read only where `local` Hmux can look it up. It is
 * resolved once, so nothing named the same later takes over a follow. */
export function unlistedReader({ query, opts, backend, loadRegistry, readSession, local = false, requestBackend, onProject,
  findSession = (signal) => wholeSessionPair({ sessionId: query, alone: true, registry: loadRegistry(),
    list: (keep) => sessionCensus(keep, { backend: local ? undefined : backend, signal }) }) }) {
  const isId = idBeginning(query) !== null;
  const asSession = async (signal, unlisted = false) => {
    const { error, ...session } = await findSession(signal);
    if (error) throw new Error(error.message);
    return session.workspaceId || (local && unlisted) ? readSession(session) : null;
  };
  const choose = async (signal) => {
    const lists = !backend.error && backend.profile?.expected?.capabilities?.includes("agent_spawn.list");
    const { agent, observation, session, error } = lists
      ? await locateAgent({ selector: query, backend, registry: loadRegistry(),
        requestBackend: requestWithin({ deadlineMs: opts.deadlineMs === undefined ? undefined : Number(opts.deadlineMs), signal }, requestBackend),
        retry: (agentId) => ["read", agentId, ...(opts.backendSpecified ? ["--backend", backend.profile.id] : [])],
      }).catch((failed) => ({ error: failed }))
      : { error: backend.error ?? { code: "run_not_found", message: `No Agent or Session named ${query} was found.` } };
    if (agent || observation) {
      onProject?.({
        projectId: observation?.projectionContext?.project?.projectId ?? agent?.projectId,
        projectPath: observation?.projectionContext?.project?.rootPath ?? agent?.cwd,
        projectName: agent?.project,
      });
    }
    if (session) return readSession(session);
    signal?.throwIfAborted?.();
    if (error) {
      const unnamed = !lists || error.code === "run_not_found";
      const found = !error.candidates && (unnamed || isId) ? await asSession(signal, unnamed || wholeSessionId(query)) : null;
      if (found) return found;
      throw Object.assign(new Error(error.candidates ? ambiguousSelectionText(error) : error.message ?? error.code), { code: error.code });
    }
    const conversation = conversationReader({ agent: { id: agent.agentId }, opts, backend, requestBackend, onProject });
    if (!isId || agentRuntimeChatBinding(observation)) return conversation;
    try {
      const first = await conversation(signal);
      let read = false;
      return async (later) => (read ? conversation(later) : (read = true, first));
    } catch (failed) {
      signal?.throwIfAborted?.();
      const found = await asSession(signal);
      if (!found) throw failed;
      return found;
    }
  };
  let read;
  return async (signal) => {
    read ??= await choose(signal);
    return read(signal);
  };
}

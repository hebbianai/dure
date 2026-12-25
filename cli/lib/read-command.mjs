import { collectBackendAgentTranscript, formatBackendAgentTranscript } from "./agent-transcript-command.mjs";
import { locateAgent } from "./agent-current-session.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { ambiguousSelectionText } from "./run-agent-selection.mjs";
import { SessionCaptureError } from "./local-session-read.mjs";
import { collectSessionRead, formatSessionRead, sessionReadExitCode } from "./session-read.mjs";

export const READ_HELP = `dure read — observe a terminal screen or Chat conversation

Usage:
  dure read <agent-or-session> [-n N] [--workspace ID] [--deadline-ms N] [--json]
  dure read <session-id> --workspace ID --backend ID [-n N] [--json]
  dure read <agent-or-session> --follow [-n N]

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
export function conversationReader({ query, agent, opts, backend, loadRegistry }) {
  const profile = agent?.interactionProfile;
  let identity = agent
    ? { agentId: agent.id, expectedInteractionSessionId: profile?.interactionSessionId }
    : { selector: query, registry: loadRegistry(), workspaceId: opts.workspace, short: !opts.json };
  return async (signal) => {
    const transcript = await collectBackendAgentTranscript({
      ...identity, backend, signal,
      deadlineMs: opts.deadlineMs === undefined ? undefined : Number(opts.deadlineMs),
      entryLimit: opts.all ? null : opts.lines || 20,
    });
    identity = { agentId: transcript.binding.agentId, expectedInteractionSessionId: transcript.binding.interactionSessionId };
    return { text: formatBackendAgentTranscript(transcript, { json: opts.json }), notice: "" };
  };
}

/** Read and follow what `query` names where the app's list has no running
 * Agent of that name: the Agent its backend finds by it (locateAgent), a
 * terminal through `readSession(session)` in the Session it runs in now, a
 * Chat agent through its conversation. Anything else is an exact Session,
 * which `readSession()` reads, when `mayBeSession`. It is resolved once, so a
 * later Run with the same name cannot take over a follow, within the read's
 * own deadline and until it is interrupted. */
export function unlistedReader({ query, opts, backend, loadRegistry, readSession, mayBeSession = false,
  requestBackend = performBackendProfileRequest }) {
  const choose = async (signal) => {
    const deadline = opts.deadlineMs === undefined ? {} : { deadlineMs: Number(opts.deadlineMs) };
    if (mayBeSession && (backend.error || !backend.profile?.expected?.capabilities?.includes("agent_spawn.list"))) return readSession();
    if (backend.error) throw backend.error;
    const { agent, session, error } = await locateAgent({ selector: query, backend, registry: loadRegistry(),
      requestBackend: (profile, request, options) => requestBackend(profile, request, { ...options, ...deadline, signal }),
      retry: (agentId) => ["read", agentId, ...(opts.backendSpecified ? ["--backend", backend.profile.id] : [])] });
    if (mayBeSession && error?.code === "run_not_found") return readSession();
    if (error) {
      throw Object.assign(new Error(error.candidates ? ambiguousSelectionText(error) : error.message ?? error.code), { code: error.code });
    }
    return session ? readSession(session) : conversationReader({ agent: { id: agent.agentId }, opts, backend });
  };
  let read;
  return async (signal) => {
    read ??= await choose(signal);
    return read(signal);
  };
}

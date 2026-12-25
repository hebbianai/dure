// A Session and its workspace as `dure ls` text shows them (#2924): by the
// beginning of each ID (short-id.mjs). A command that takes `<session>
// --workspace <workspace>` takes either or both as they are shown, and they
// select one Session of the census, as scripts pass a row on. A name or a
// whole ID in the app's list selects by itself first (matchingAgents), so a
// name that looks like a beginning wins.
import { loadSessionClientProjection, matchingAgents } from "./client-registry.mjs";
import { hmuxCommand } from "./hmux-command.mjs";
import { idFits as fits, shortForm } from "./short-id.mjs";

/** The census rows `keep` selects, read without probing a Session, since only
 * their IDs are asked for. A backend gets the usual budget: released ones fail
 * a listing with none. `collect` reads one page (collectSessionQuery). */
export async function sessionCensus(keep, { backend = null, requestBackend, signal, collect } = {}) {
  const { collectFilteredSessionQuery } = await import("./session-census.mjs");
  return collectFilteredSessionQuery({ action: "list", hmuxCommand: hmuxCommand(), backend, requestBackend, signal,
    ...(backend ? {} : { probeBudgetMs: 0 }) },
    keep, collect);
}

// Each command refuses with its own code for a target that is not unique.
function ambiguous(count, typed, lines) {
  return { error: { message: [`${count} match ${typed}. Retry with one of them:`, ...lines].join("\n") } };
}

/** The whole Session and workspace IDs that `sessionId` and `workspaceId`
 * select, each typed whole or as a beginning. `list(keep)` reads the census
 * (sessionCensus). Without a workspace, a Session is looked up only when the
 * command takes one `alone`, and an Agent of the app's list whose ID it
 * begins is one more that fits, wherever its Session is. Several that fit are
 * refused with each one whole, since --json carries the message too; none
 * keeps what was typed, so the command answers as it did, and a workspace
 * beginning still selects the workspace for an Agent in it. */
export async function wholeSessionPair({ sessionId, workspaceId, alone = false, registry, list }) {
  const named = matchingAgents(registry, sessionId, { beginnings: false }).length > 0;
  const word = shortForm(sessionId) && !named ? sessionId : undefined;
  const scoped = typeof workspaceId === "string";
  const unchanged = { sessionId, workspaceId };
  if (scoped ? word === undefined && !shortForm(workspaceId) : !alone || word === undefined) return unchanged;
  const report = await list((session) => !scoped || fits(session.workspaceId, workspaceId));
  if (report.kind !== "dure.sessions.list") return unchanged;
  const complete = report.inventoryComplete;
  const agents = word === undefined ? [] : matchingAgents(registry, word);
  const pairs = word === undefined ? [] : report.sessions.filter((session) => fits(session.sessionId, word) ||
    agents.some((agent) => agent.sessionId === session.sessionId));
  // A workspace narrows to the census; without one, a listed Agent outside it
  // fits too, such as a Chat runtime.
  const elsewhere = scoped ? [] : agents.filter((agent) => !pairs.some((session) => session.sessionId === agent.sessionId));
  if (pairs.length === 1 && elsewhere.length === 0 && complete) {
    return { sessionId: pairs[0].sessionId, workspaceId: pairs[0].workspaceId };
  }
  const typed = scoped ? `${sessionId ?? ""} --workspace ${workspaceId}`.trim() : sessionId;
  if (pairs.length > 0) {
    return ambiguous(`${complete ? "" : "More than "}${pairs.length + elsewhere.length} Sessions`, typed, [
      ...pairs.map((session) => `  ${session.sessionId} --workspace ${session.workspaceId}`),
      ...elsewhere.map((agent) => `  ${agent.id}`)]);
  }
  const workspaces = [...new Set(report.sessions.map((session) => session.workspaceId))];
  if (!scoped || !shortForm(workspaceId) || workspaces.length === 0) return unchanged;
  if (workspaces.length === 1 && complete) return { sessionId, workspaceId: workspaces[0] };
  return ambiguous(`${complete ? "" : "More than "}${workspaces.length} workspaces`, typed,
    workspaces.map((id) => `  --workspace ${id}`));
}

// Where each command parsed by parseOpts takes its Session, by position.
// `alone` marks a command that takes a Session without its workspace. Read
// looks for an Agent first, and then for a Session alone (cmdRead).
// Transcript selects an Agent, so its Agent selection takes the beginning of
// a workspace there, among the Agents' workspaces rather than the live ones.
const SESSION_WORDS = { read: { at: 0 }, attach: { at: 0 } };

function sessionWord(cmd, rest) {
  if (cmd === "sessions") return rest[0] === "show" ? { at: 1, alone: true } : null;
  if (cmd === "hmux") return rest[0] === "rehost" && ["start", "status", "retry"].includes(rest[1]) ? { at: 2 } : null;
  return Object.hasOwn(SESSION_WORDS, cmd) ? SESSION_WORDS[cmd] : null;
}

/** `opts` of a command parsed by parseOpts, with the Session and workspace it
 * takes made whole (wholeSessionPair). `context(load)` gives the app's list
 * and the selected backend, as for `dure ls`; `fail` refuses. */
export async function sessionPairOptions(cmd, opts, context, fail) {
  const word = sessionWord(cmd, opts.rest);
  if (!word || (opts.workspace === undefined && !word.alone)) return opts;
  // A command missing its Session word answers with its own usage.
  const at = word.at !== null && word.at < opts.rest.length ? word.at : null;
  const sessionId = at === null ? undefined : opts.rest[at];
  if (!shortForm(sessionId) && !shortForm(opts.workspace)) return opts;
  const { registry, backend } = await context(loadSessionClientProjection);
  const pair = await wholeSessionPair({ sessionId, workspaceId: opts.workspace, alone: word.alone, registry,
    list: (keep) => sessionCensus(keep, { backend }) });
  if (pair.error) return fail(pair.error.message);
  return { ...opts, rest: at === null ? opts.rest : opts.rest.with(at, pair.sessionId),
    workspace: pair.workspaceId };
}

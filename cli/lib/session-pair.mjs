// A Session and its workspace as `dure ls` text shows them (#2924): by the
// beginning of each ID (short-id.mjs). A command that takes `<session>
// --workspace <workspace>` takes either or both as they are shown, and they
// select one Session of the census, as scripts pass a row on. A name, or a
// Session of an Agent in the app's list, selects by itself first
// (matchingAgents), so a name that looks like a beginning wins.
import { loadSessionClientProjection, matchingAgents } from "./client-registry.mjs";
import { hmuxCommand } from "./hmux-command.mjs";
import { beginsWith, idBeginning, shortForm } from "./short-id.mjs";

const fits = (id, text) => id === text || (shortForm(text) && beginsWith(id, idBeginning(text)));

/** The census rows `keep` selects, read without probing a Session, since only
 * their IDs are asked for. `collect` reads one page (collectSessionQuery). */
export async function sessionCensus(keep, { backend = null, collect } = {}) {
  const { collectFilteredSessionQuery } = await import("./session-census.mjs");
  return collectFilteredSessionQuery({ action: "list", hmuxCommand: hmuxCommand(), backend, probeBudgetMs: 0 },
    keep, collect);
}

// Each command refuses with its own code for a target that is not unique.
function ambiguous(count, typed, lines) {
  return { error: { message: [`${count} match ${typed}. Retry with one of them:`, ...lines].join("\n") } };
}

/** The whole Session and workspace IDs that `sessionId` and `workspaceId`
 * select, each typed whole or as a beginning. `list(keep)` reads the census
 * (sessionCensus). Without a workspace, a Session is looked up only when the
 * command takes one `alone`. Several that fit are refused with each one
 * whole, since --json carries the message too; none keeps what was typed, so
 * the command answers as it did, and a workspace beginning still selects the
 * workspace for an Agent in it. */
export async function wholeSessionPair({ sessionId, workspaceId, alone = false, registry, list }) {
  const word = shortForm(sessionId) && matchingAgents(registry, sessionId).length === 0 ? sessionId : undefined;
  const scoped = typeof workspaceId === "string";
  const unchanged = { sessionId, workspaceId };
  if (scoped ? word === undefined && !shortForm(workspaceId) : !alone || word === undefined) return unchanged;
  const report = await list((session) => !scoped || fits(session.workspaceId, workspaceId));
  if (report.kind !== "dure.sessions.list") return unchanged;
  const complete = report.inventoryComplete;
  const pairs = word === undefined ? [] : report.sessions.filter((session) => fits(session.sessionId, word));
  if (pairs.length === 1 && complete) return { sessionId: pairs[0].sessionId, workspaceId: pairs[0].workspaceId };
  const typed = scoped ? `${sessionId ?? ""} --workspace ${workspaceId}`.trim() : sessionId;
  if (pairs.length > 0) {
    return ambiguous(`${complete ? "" : "More than "}${pairs.length} Sessions`, typed,
      pairs.map((session) => `  ${session.sessionId} --workspace ${session.workspaceId}`));
  }
  const workspaces = [...new Set(report.sessions.map((session) => session.workspaceId))];
  if (!scoped || !shortForm(workspaceId) || workspaces.length === 0) return unchanged;
  if (workspaces.length === 1 && complete) return { sessionId, workspaceId: workspaces[0] };
  return ambiguous(`${complete ? "" : "More than "}${workspaces.length} workspaces`, typed,
    workspaces.map((id) => `  --workspace ${id}`));
}

// Where each command parsed by parseOpts takes its Session, by position.
const SESSION_WORDS = { read: { at: 0, alone: true }, attach: { at: 0 }, inspect: { at: 0 }, transcript: { at: null } };

function sessionWord(cmd, rest) {
  if (cmd === "sessions") return rest[0] === "show" ? { at: 1 } : null;
  if (cmd === "hmux") return rest[0] === "rehost" && ["start", "status", "retry"].includes(rest[1]) ? { at: 2 } : null;
  return Object.hasOwn(SESSION_WORDS, cmd) ? SESSION_WORDS[cmd] : null;
}

/** `opts` of a command parsed by parseOpts, with the Session and workspace it
 * takes made whole (wholeSessionPair). `context(load)` gives the app's list
 * and the selected backend, as for `dure ls`; `fail` refuses. */
export async function sessionPairOptions(cmd, opts, context, fail) {
  const word = sessionWord(cmd, opts.rest);
  if (!word || (opts.workspace === undefined && !word.alone)) return opts;
  const sessionId = word.at === null ? undefined : opts.rest[word.at];
  if (!shortForm(sessionId) && !shortForm(opts.workspace)) return opts;
  const { registry, backend } = await context(loadSessionClientProjection);
  const pair = await wholeSessionPair({ sessionId, workspaceId: opts.workspace, alone: word.alone, registry,
    list: (keep) => sessionCensus(keep, { backend }) });
  if (pair.error) return fail(pair.error.message);
  return { ...opts, rest: word.at === null ? opts.rest : opts.rest.with(word.at, pair.sessionId),
    workspace: pair.workspaceId };
}

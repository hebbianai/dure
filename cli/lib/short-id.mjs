// Dure IDs as text shows them and as people type them (#2924).
//
// A generated ID is a kind and a random part, such as `agent-970661a0…`,
// `session-…`, `runtime-native-…`, `managed_shell_…`, a backend generation
// `local-v1-…`, or the random part alone. Text shows the first 8 characters of the random part, more only where
// 8 fit two IDs, as git shows commits. `--json`, the store, the protocol and
// the logs keep whole IDs. A typed beginning of 6 or more characters, with or
// without its kind, selects the IDs that start with it; the caller refuses one
// that fits several. Any other ID, such as a project or account ID, is shown
// and selected whole.

const GENERATED = /^((?:[a-z][a-z0-9]*[-_])*)([0-9a-f]{16,})$/;
const BEGINNING = /^((?:[a-z][a-z0-9]*[-_])*)([0-9a-f]{6,})$/;

const SHORT_ID_LENGTH = 8;

/** The random part of a generated ID, or null for any other value. */
function randomPart(id) {
  const match = typeof id === "string" ? GENERATED.exec(id) : null;
  return match ? match[2] : null;
}

/** A typed ID beginning, as `{ text, kind, part }`, or null: at least 6
 * characters of a random part, with or without its kind in front. */
export function idBeginning(text) {
  const match = typeof text === "string" ? BEGINNING.exec(text) : null;
  return match ? { text, kind: match[1], part: match[2] } : null;
}

/** Whether `text` is typed as a beginning rather than a whole ID: a random
 * part alone, as text shows it, or a kind with fewer characters after it than
 * a generated ID has. */
export const shortForm = (text) => {
  const beginning = idBeginning(text);
  return beginning !== null && (beginning.kind === "" || randomPart(text) === null);
};

/** Whether `text` is a whole generated ID that is neither an Agent's nor a
 * Run's, so that a command which takes those or a Session means a Session. */
export const wholeSessionId = (text) => idBeginning(text) !== null && !shortForm(text) && !/^(agent|spawn)-/u.test(text);

/** Whether a generated `id` starts with `beginning` (idBeginning): its random
 * part does, or, when it was typed with its kind, the whole ID does. */
export function beginsWith(id, beginning) {
  const part = randomPart(id);
  if (part === null || !beginning) return false;
  return beginning.kind ? id.startsWith(beginning.text) : part.startsWith(beginning.part);
}

/** Whether `typed` selects `id`: it is that ID, or a beginning (shortForm)
 * that `id` starts with. Whether it selects only that one is the caller's to
 * tell among the IDs it has. */
export const idFits = (id, typed) => id === typed || (shortForm(typed) && beginsWith(id, idBeginning(typed)));

const sharedLength = (left, right) => {
  let length = 0;
  while (right !== undefined && length < left.length && left[length] === right[length]) length += 1;
  return length;
};

/** How text shows the IDs among `ids`: a function that gives each generated
 * one as the first 8 characters of its random part, more where 8 fit another
 * random part among them or begin one of the `besides` words, and any other
 * ID whole. IDs with the same random part show the same. */
export function shortIds(ids, besides = []) {
  const parts = [...new Set([...ids].map(randomPart).filter((part) => part !== null))];
  const words = besides.map((word) => idBeginning(word)?.part).filter((part) => part !== undefined);
  // Sorted, each part shares the most characters with a neighbour.
  const sorted = [...new Set([...parts, ...words])].sort();
  const lengths = new Map(sorted.map((part, index) => [part,
    Math.max(SHORT_ID_LENGTH, 1 + Math.max(sharedLength(part, sorted[index - 1]), sharedLength(part, sorted[index + 1])))]));
  return (id) => {
    const part = randomPart(id);
    return part === null ? id : part.slice(0, lengths.get(part) ?? SHORT_ID_LENGTH);
  };
}

/** One ID as text shows it alone (shortIds). */
export const shortId = (id) => shortIds([id])(id);

/** A name as text shows it: as `show` gives `id` when the name is that ID,
 * as it is for an Agent known only by its ID. */
export const nameOrShortId = (name, id, show = shortId) => (name === id ? show(id) : name);

/** How a SESSION column shows each of `sessions`, the Sessions its rows are
 * bound to: `workspace/session`, each by the beginning that read, attach and
 * send take among them (#2924), or `-` for none. */
export function sessionCells(sessions) {
  const show = shortIds(sessions.flatMap((session) => (session ? [session.workspaceId, session.sessionId] : [])));
  return (session) => (session ? `${show(session.workspaceId)}/${show(session.sessionId)}` : "-");
}

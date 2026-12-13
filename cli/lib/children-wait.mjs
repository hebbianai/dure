import { Buffer } from "node:buffer";
import { UNREAD_CHILD_REASONS } from "./run-children.mjs";
import { boundedString } from "./session-runtime-projection.mjs";

/**
 * When `dure wait --children MODE` is met, judged on one observation of
 * every child after another. A child is settled when it finished a turn and
 * is idle, exited, needs input or approval, or its launch failed or stopped
 * short; "working", "launching" and "unobservable" are not.
 *
 * Each settled state lists the fields that tell one of its outcomes from
 * another where the backend doesn't name the outcome (`outcomeId`), as its
 * own marker does: a turn or a wait by its turn position, an exit by its
 * Session, a launch once per Run.
 */
const OUTCOME_FIELDS = Object.freeze({
  turn_completed: ["turnCompletedCount", "turnCompletedSequence"],
  attention_required: ["attention", "turnCompletedCount", "turnCompletedSequence"],
  exited: ["sessionId"],
  launch_failed: [],
  launch_incomplete: [],
});
const isSettled = (child) => Object.hasOwn(OUTCOME_FIELDS, child.state);
const ACTION_REQUIRED_STATES = new Set([
  "attention_required",
  "launch_failed",
  "launch_incomplete",
]);

/** The children each mode counts in an observation, and whether they are
 * enough: every child settled, one settled, or one settled anew. */
const MODES = Object.freeze({
  all: { counted: ({ settled }) => settled, met: (counted, children) => counted.length === children.length },
  any: { counted: ({ settled }) => settled, met: (counted) => counted.length > 0 },
  next: { counted: ({ fresh }) => fresh, met: (counted) => counted.length > 0 },
});
export const CHILDREN_WAIT_MODES = Object.freeze(Object.keys(MODES));

const CURSOR_PREFIX = "c1.";
const MAX_CURSOR_LENGTH = 65536;

/** The outcome a settled child's reading reports, as one comparable value.
 * Two readings of one outcome match. */
function outcomeMark(child) {
  return child.outcomeId ??
    [child.state, ...OUTCOME_FIELDS[child.state].map((field) => child[field] ?? "")].join("/");
}

function encodeCursor(marks) {
  return CURSOR_PREFIX + Buffer.from(JSON.stringify(Object.fromEntries(marks))).toString("base64url");
}

/** The settled children an earlier result's `observation.cursor` names,
 * keyed by Run operation ID; null when the text is not such a cursor. */
export function parseChildrenCursor(text) {
  if (typeof text !== "string" || !text.startsWith(CURSOR_PREFIX) || text.length > MAX_CURSOR_LENGTH) return null;
  let marks;
  try {
    marks = JSON.parse(Buffer.from(text.slice(CURSOR_PREFIX.length), "base64url").toString("utf8"));
  } catch {
    return null;
  }
  if (marks === null || typeof marks !== "object" || Array.isArray(marks)) return null;
  const entries = Object.entries(marks);
  return entries.every(([operationId, mark]) => boundedString(operationId) && boundedString(mark))
    ? new Map(entries)
    : null;
}

/**
 * Judges each observation of a parent's children for one wait. It keeps
 * the outcome each child last read settled on, so `next` counts a child
 * only when it settles anew: on another outcome, or again after it was seen
 * working. A failed reading keeps what the wait knew; a child it has no
 * reading of yet counts once it reads settled, so a settlement is never
 * hidden at the cost of one early return. The wait starts from `after`, an
 * earlier result's cursor, or else from its own first observation. Every
 * judgement carries the cursor to resume from.
 */
export function childrenCondition(mode, after = null) {
  const { counted: countedOf, met } = MODES[mode];
  let seen = after;
  return (children) => {
    const marks = new Map();
    const fresh = [];
    for (const child of children) {
      const last = seen?.get(child.operationId);
      if (UNREAD_CHILD_REASONS.has(child.reason)) {
        if (last !== undefined) marks.set(child.operationId, last);
      } else if (isSettled(child)) {
        const mark = outcomeMark(child);
        if (seen && mark !== last) fresh.push(child);
        marks.set(child.operationId, mark);
      }
    }
    seen = marks;
    const counted = countedOf({ settled: children.filter(isSettled), fresh });
    return {
      met: met(counted, children),
      actionRequired: counted.some((child) => ACTION_REQUIRED_STATES.has(child.state)),
      // Every child that could still count is one dure wait can't observe.
      unobservable: children.every((child) => counted.includes(child) || child.state === "unobservable"),
      cursor: encodeCursor(marks),
    };
  };
}

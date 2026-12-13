import { Buffer } from "node:buffer";
import { UNREAD_CHILD_REASONS } from "./run-children.mjs";
import { boundedString } from "./session-runtime-projection.mjs";

/**
 * When `dure wait --children MODE` is met, judged on one observation of
 * every child after another. A child is settled when it finished a turn and
 * is idle, exited, needs input or approval, or its launch failed or stopped
 * short; "working", "launching" and "unobservable" are not.
 */
const SETTLED_STATES = new Set([
  "turn_completed",
  "exited",
  "attention_required",
  "launch_failed",
  "launch_incomplete",
]);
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

/** A settled child's reading as one comparable value: its state, what it
 * waits on and its turn position. Two readings of one settlement match. */
function settlementMark(child) {
  return [child.state, child.attention, child.turnCompletedCount, child.turnCompletedSequence]
    .map((part) => part ?? "")
    .join("/");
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
 * each child's last settlement, so `next` counts a child only when it
 * settles anew: it finished another turn, settles differently, or settles
 * again after it was seen working. A failed reading changes nothing. The
 * wait starts from `after`, an earlier result's cursor, or else from its own
 * first observation. Every judgement carries the cursor to resume from.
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
      } else if (SETTLED_STATES.has(child.state)) {
        const mark = settlementMark(child);
        if (seen && mark !== last) fresh.push(child);
        marks.set(child.operationId, mark);
      }
    }
    seen = marks;
    const counted = countedOf({ settled: children.filter((child) => SETTLED_STATES.has(child.state)), fresh });
    return {
      met: met(counted, children),
      actionRequired: counted.some((child) => ACTION_REQUIRED_STATES.has(child.state)),
      // Every child that could still count is one dure wait can't observe.
      unobservable: children.every((child) => counted.includes(child) || child.state === "unobservable"),
      cursor: encodeCursor(marks),
    };
  };
}

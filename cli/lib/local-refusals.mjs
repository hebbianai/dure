// Counts the actions a check stopped on this computer, and what came of the
// next try, from the records a backend already keeps (#2891). Read-only: it
// starts no backend, changes no store and sends nothing. The result holds only
// counts and codes, never an agent, an account, an ID, a path or message text.
import { existsSync } from "node:fs";
import { hasTable, inSnapshot, openStoreReadOnly, readTransitionRecord } from "./backend-records.mjs";

const WINDOW_DAYS = 30;
const DAY_MS = 86_400_000;
const TEXT_ROWS = 8;
/** The form of every code a backend records as a reason (`is_reason_code`). */
const REASON_CODE = /^[a-z0-9_]{1,128}$/u;
/** Dure waits for the person's own answer: a sign-in, folder trust, a mode. */
const WAITS_FOR_PERSON = /^agent_spawn_(?:prompt_behind|waiting_for)_/u;
/** What the records can't say yet, so that nobody takes the counts for all. */
const GAPS = [
  // A start stopped before its first stage looks like a preview; a refused
  // send, attachment, connection or disabled button leaves no record at all.
  "refusals_before_a_record",
  "deciding_release",
  // Who asked, or took the next step: a person, an agent or Dure itself. A
  // kept sleep can also be a restart someone asked for.
  "request_origin",
  // A wait for an idle agent can ask again under a new request key.
  "retries_under_a_new_request",
];

function reasonCode(...candidates) {
  return candidates.find((value) => typeof value === "string" && REASON_CODE.test(value)) ?? "unknown";
}

/** One start as an action, from its journal's outcomes in order. */
function readStart(state, outcomes) {
  const failures = outcomes.filter((event) => event.kind === "stage_failed");
  // The backend's own rule (`prompt_write_is_uncertain`): text may have
  // reached the terminal, so nobody can say the start was refused.
  const refused = failures.filter((event) => (
    event.stage !== "prompt_delivery" || event.may_have_written === 0 || WAITS_FOR_PERSON.test(event.error_code)
  ));
  const start = { operation: "start", counted: true, refusals: 0 };
  const [first] = failures;
  if (!first) return { ...start, uncertain: state === "prompt_delivery_uncertain" || state === "manual_intervention_required" };
  if (!refused.includes(first)) return { ...start, uncertain: true };
  let nextTry = "notObserved";
  if (failures.length > 1) nextTry = refused.includes(failures[1]) ? "refused" : "unknown";
  else if (state === "succeeded") nextTry = "succeeded";
  else if (outcomes.some((event) => event.kind === "retry_authorized")) nextTry = "unknown";
  const waited = WAITS_FOR_PERSON.test(first.error_code);
  return { ...start, counted: !waited, refusals: refused.length, reason: reasonCode(first.error_code), nextTry };
}

function readStarts(store, sinceMs) {
  // Preview alone writes a receipt that holds only the plan.
  const receipts = store.prepare(`
    SELECT operation_id, state FROM agent_spawn_receipts WHERE created_at_ms >= ? AND last_sequence > 1
  `).all(sinceMs);
  const outcomes = new Map(receipts.map((receipt) => [receipt.operation_id, []]));
  const events = store.prepare(`
    SELECT operation_id, kind, body ->> '$.stage' AS stage, body ->> '$.error_code' AS error_code,
      body ->> '$.may_have_written' AS may_have_written
    FROM (
      SELECT operation_id, sequence, body_json AS body, body_json ->> '$.kind' AS kind
      FROM agent_spawn_events WHERE recorded_at_ms >= ? AND json_valid(body_json)
    )
    WHERE kind IN ('stage_failed', 'retry_authorized')
    ORDER BY operation_id, sequence
  `).all(sinceMs);
  for (const event of events) outcomes.get(event.operation_id)?.push(event);
  return receipts.map((receipt) => readStart(receipt.state, outcomes.get(receipt.operation_id)));
}

function transitionOperation({ record, intent, movesAccount }) {
  if (record.deferredTarget) return record.deferredTarget.state === "requested" ? "reopen" : "sleep";
  if (movesAccount) return "account_move";
  return intent.targetInteractionProfile !== intent.source.interactionProfile || intent.workspaceMove ? "move" : "restart";
}

function readTransition(row) {
  const read = readTransitionRecord(row);
  if (!read) return null;
  const { record, intent } = read;
  // A switch also supersedes a sleeping agent's record, which refused nothing.
  const refused = ["source_retained", "repair_required"].includes(row.state)
    || (row.state === "superseded" && Boolean(record.targetFailure));
  const reason = reasonCode(record.retainedReason, record.targetFailure?.providerCode, record.targetFailure?.kind);
  return {
    id: row.operation_id,
    operation: transitionOperation(read),
    state: row.state,
    refused,
    reason,
    predecessor: record.predecessorOperationId,
    successor: record.supersededByOperationId,
    // The same source, activity and reason: one refusal that goes on.
    continuing: JSON.stringify([row.agent_id, intent.sourceAuthority, intent.sourceStopPolicy, reason]),
  };
}

/** Account moves, restarts and wakes as actions: a retry the records link to a refused try belongs to its action. */
function transitionActions(transitions) {
  const byId = new Map(transitions.map((transition) => [transition.id, transition]));
  const actions = [];
  for (const first of transitions) {
    if (first.operation === "sleep") continue;
    // The link only makes a retry when the earlier try was refused. An
    // earlier try that isn't here began before the window, or can't be read.
    if (first.predecessor && (byId.get(first.predecessor)?.refused ?? true)) continue;
    const tries = [first];
    for (let next = first; next?.refused && next.successor;) {
      next = byId.get(next.successor);
      if (!next || tries.includes(next)) break;
      tries.push(next);
    }
    const [, second] = tries;
    let nextTry = first.successor ? "unknown" : "notObserved";
    if (second?.refused) nextTry = "refused";
    else if (second?.state === "committed") nextTry = "succeeded";
    actions.push({
      operation: first.operation,
      counted: first.operation === "account_move",
      refusals: first.refused ? tries.filter((item) => item.refused).length : 0,
      reason: first.reason,
      nextTry,
    });
  }
  return actions;
}

const noTries = () => ({ succeeded: 0, refused: 0, unknown: 0, notObserved: 0 });

function add(total, action) {
  total.blockedActions += 1;
  total.rawRefusals += action.refusals;
  total.nextTry[action.nextTry] += 1;
}

function summarize({ actions, sleeps, unreadable }) {
  const total = { blockedActions: 0, rawRefusals: 0, nextTry: noTries() };
  const rows = new Map();
  const blocked = actions.filter((action) => action.refusals > 0);
  for (const action of blocked) {
    const key = `${action.operation} ${action.reason}`;
    if (!rows.has(key)) {
      rows.set(key, {
        operation: action.operation, firstReason: action.reason, release: "unknown",
        blockedActions: 0, rawRefusals: 0, nextTry: noTries(),
      });
    }
    add(rows.get(key), action);
    add(total, action);
  }
  const keptAwake = sleeps.filter((sleep) => sleep.refused);
  return {
    schemaVersion: 1,
    windowDays: WINDOW_DAYS,
    coverage: "partial",
    gaps: [...GAPS, ...(unreadable > 0 ? ["unreadable_records"] : [])],
    ...total,
    rows: [...rows.values()].sort((a, b) => b.blockedActions - a.blockedActions || b.rawRefusals - a.rawRefusals),
    uncertainOutcomes: actions.filter((action) => action.uncertain).length,
    sleep: {
      rawRefusals: keptAwake.length,
      continuingRefusals: new Set(keptAwake.map((sleep) => sleep.continuing)).size,
    },
    // Only reviewed evidence can call a block a mistake, so there is no rate yet.
    reliability: {
      eligible: actions.filter((action) => action.counted).length,
      confirmedMistakes: 0,
      needsReview: blocked.filter((action) => action.counted).length,
      rate: null,
    },
  };
}

/** The refusals of the last 30 days in the backend store at `storePath`. It never throws: what can't be read is `unavailable`. */
export async function inspectLocalRefusals({ storePath, now = Date.now(), timeout = 1_000 }) {
  const unavailable = (reason) => ({ schemaVersion: 1, windowDays: WINDOW_DAYS, coverage: "unavailable", gaps: [reason] });
  if (!existsSync(storePath)) return unavailable("no_store");
  let store;
  try {
    store = await openStoreReadOnly(storePath, { timeout });
    return inSnapshot(store, () => {
      if (!["agent_spawn_receipts", "agent_spawn_events", "agent_runtime_transitions"].every((name) => hasTable(store, name))) {
        return unavailable("unsupported_store");
      }
      const sinceMs = now - WINDOW_DAYS * DAY_MS;
      const read = store.prepare(`
        SELECT operation_id, agent_id, state, record_json FROM agent_runtime_transitions
        WHERE created_at_ms >= ? ORDER BY created_at_ms, operation_id
      `).all(sinceMs).map(readTransition);
      const transitions = read.filter(Boolean);
      return summarize({
        actions: [...readStarts(store, sinceMs), ...transitionActions(transitions)],
        sleeps: transitions.filter((transition) => transition.operation === "sleep"),
        unreadable: read.length - transitions.length,
      });
    });
  } catch (error) {
    // SQLITE_BUSY and SQLITE_LOCKED, with their extended codes.
    if ([5, 6].includes(error?.errcode & 0xff)) return unavailable("store_locked");
    return unavailable(error?.code === "ERR_UNKNOWN_BUILTIN_MODULE" ? "sqlite_unavailable" : "store_unreadable");
  } finally {
    store?.close();
  }
}

function tries({ succeeded, refused, unknown, notObserved }) {
  return `${succeeded} succeeded, ${refused} refused, ${unknown} unknown, ${notObserved} not observed`;
}

export function formatRefusalLines(refusals) {
  if (!refusals) return [];
  const head = ["refusals:", `  window: last ${refusals.windowDays} days`, `  coverage: ${refusals.coverage}`];
  if (refusals.coverage === "unavailable") return [...head, `  reason: ${refusals.gaps.join(", ")}`];
  const { reliability, rows, sleep } = refusals;
  return [
    ...head,
    `  not_recorded: ${refusals.gaps.join(", ")}`,
    `  blocked_actions: ${refusals.blockedActions} (${refusals.rawRefusals} refusals)`,
    `  next_try: ${tries(refusals.nextTry)}`,
    ...rows.slice(0, TEXT_ROWS).map((row) => (
      `  - ${row.operation} ${row.firstReason}: ${row.blockedActions} blocked; next try ${tries(row.nextTry)}`)),
    ...(rows.length > TEXT_ROWS ? [`  - ${rows.length - TEXT_ROWS} more with --json`] : []),
    `  uncertain_outcomes: ${refusals.uncertainOutcomes}`,
    `  sleep_refusals: ${sleep.continuingRefusals} (${sleep.rawRefusals} attempts)`,
    `  starts_and_account_moves: ${reliability.eligible}, ${reliability.needsReview} to review, ${reliability.confirmedMistakes} confirmed mistakes, rate ${reliability.rate ?? "unknown"}`,
  ];
}

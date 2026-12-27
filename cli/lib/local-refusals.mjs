// Counts the actions a check stopped on this computer, and what came of the
// next try, from the records a backend already keeps (#2891). It starts no
// backend, writes no record and sends nothing. The result holds only
// counts and codes, never an agent, an account, an ID, a path or message text.
import { existsSync } from "node:fs";
import { hasTable, inSnapshot, openStoreReadOnly, readTransitionRecord } from "./backend-records.mjs";
import { fellBackToChat, readRefusals, refusalLink } from "./refusal-records.mjs";
import { waitsForPerson } from "./run-startup-gate.mjs";

const WINDOW_DAYS = 30;
const DAY_MS = 86_400_000;
const TEXT_ROWS = 8;
/** The form of every code a backend records as a reason (`is_reason_code`). */
const REASON_CODE = /^[a-z0-9_]{1,128}$/u;
/** What discarding a start writes as its last stage's failure (agent_spawn_discard.rs): no check stopped it. */
const DISCARDED = "agent_spawn_discarded";
/** The provider was asked and never confirmed the message (`agent_input_is_unconfirmed`). */
const UNCONFIRMED = "agent_conversation_turn_unconfirmed";
/** What isn't counted, and why, so that nobody takes the counts for all. */
const GAPS = {
  file_attachments: "a file that can't be attached mostly fails in the app, before the backend sees it",
  server_connections: "each program that connects to a server, such as the app or the CLI, fails there by itself",
  disabled_buttons: "a disabled button gets no click",
  refusals_outside_the_backend: "a start or message that the app, the CLI, a phone's hub or the agent's provider refused, or that reached no backend",
  refusals_by_older_releases: "a start stopped outside its stages, or a message, has a record only from the release that began it",
  refused_preview_or_start: "a refused plan doesn't say whether someone wanted the start or only a look at it",
  deciding_release: "only messages and starts stopped outside their stages name it",
  request_origin: "most records don't say whether a person, an agent or Dure itself asked",
  tries_under_a_new_key: "a message sent again from the app, and some account switches asked for again, are new requests and count one by one",
};
const UNREADABLE = "unreadable_records";

/** The start of `dure diagnostics --since DATE` in ms, or undefined without one. Throws for any other argument. */
export function refusalsSince(args) {
  if (args.length === 0) return undefined;
  const [option, date, ...more] = args;
  // JavaScript reads 2026-02-31 as 3 March.
  const isDay = (day) => new Date(`${day}T00:00Z`).getUTCDate() === Number(day.slice(8));
  // A day alone begins at midnight here, not in UTC.
  const at = option === "--since" && more.length === 0 && /^\d{4}-\d{2}-\d{2}(T.+)?$/u.test(date ?? "") && isDay(date.slice(0, 10))
    ? new Date(date.includes("T") ? date : `${date}T00:00`).getTime() : NaN;
  if (Number.isNaN(at)) throw new Error("diagnostics takes --since with a date such as 2026-12-28 or 2026-12-28T09:30, and no other argument.");
  return at;
}

function reasonCode(...candidates) {
  return candidates.find((value) => typeof value === "string" && REASON_CODE.test(value)) ?? "unknown";
}

/** One start as an action, from its journal's outcomes in order, or `null` when nobody asked for it. */
function readStart(state, outcomes) {
  // Discarding a preview also prepares its first stage: nobody asked for that start.
  if (outcomes.length > 0 && outcomes.every((event) => event.error_code === DISCARDED)) return null;
  const failures = outcomes.filter((event) => event.kind === "stage_failed" && event.error_code !== DISCARDED);
  // The backend's own rule (`prompt_write_is_uncertain`): text may have
  // reached the terminal, so nobody can say the start was refused.
  const refused = failures.filter((event) => (
    event.stage !== "prompt_delivery" || event.may_have_written === 0 || waitsForPerson(event.error_code)
  ));
  const start = { operation: "start", eligible: true, review: false, refusals: 0 };
  if (refused.length === 0) {
    return { ...start, uncertain: failures.length > 0 || ["prompt_delivery_uncertain", "manual_intervention_required"].includes(state) };
  }
  // A wait for the person's answer is no mistake, and a check may still stop the start after it.
  const blocked = refused.filter((event) => !waitsForPerson(event.error_code));
  const counted = blocked.length > 0 ? blocked : refused;
  const [first] = counted;
  const after = outcomes.slice(outcomes.indexOf(first) + 1);
  const next = after.find((event) => failures.includes(event));
  let nextTry = "notObserved";
  if (next) nextTry = refused.includes(next) ? "refused" : "unknown";
  else if (state === "succeeded") nextTry = "succeeded";
  else if (after.some((event) => event.kind === "retry_authorized")) nextTry = "unknown";
  return {
    ...start, review: blocked.length > 0, refusals: counted.length, reason: reasonCode(first.error_code), nextTry,
    release: first.release, askedBy: first.askedBy,
  };
}

function readStarts(store, sinceMs, { starts: refusedBefore, earlier }) {
  const receipts = store.prepare(`
    SELECT operation_id, idempotency_key, state, last_sequence, receipt_json ->> '$.plan.launch.interactionProfile' AS profile
    FROM agent_spawn_receipts WHERE created_at_ms >= ?
  `).all(sinceMs);
  const outcomes = new Map(receipts.map((receipt) => [receipt.operation_id, []]));
  const events = store.prepare(`
    SELECT operation_id, at, kind, body ->> '$.stage' AS stage, body ->> '$.error_code' AS error_code,
      body ->> '$.may_have_written' AS may_have_written
    FROM (
      SELECT operation_id, sequence, recorded_at_ms AS at, body_json AS body, body_json ->> '$.kind' AS kind
      FROM agent_spawn_events WHERE recorded_at_ms >= ? AND json_valid(body_json)
    )
    WHERE kind IN ('stage_committed', 'stage_failed', 'retry_authorized')
    ORDER BY operation_id, sequence
  `).all(sinceMs);
  for (const event of events) outcomes.get(event.operation_id)?.push(event);
  const unplanned = new Map(refusedBefore);
  const starts = receipts.map((receipt) => {
    const link = refusalLink(receipt.idempotency_key);
    if (earlier.has(link)) return null;
    const before = (refusedBefore.get(link) ?? [])
      .filter((refusal) => !(receipt.profile === "structured_protocol" && fellBackToChat(refusal)));
    unplanned.delete(link);
    // Preview alone writes a receipt that holds only the plan.
    if (receipt.last_sequence === 1 && before.length === 0) return null;
    return readStart(receipt.state, [...outcomes.get(receipt.operation_id), ...before].sort((a, b) => a.at - b.at));
  });
  // A start counts by when it was first asked for.
  if (unplanned.size > 0) {
    for (const { idempotency_key } of store.prepare("SELECT idempotency_key FROM agent_spawn_receipts WHERE created_at_ms < ?").iterate(sinceMs)) {
      unplanned.delete(refusalLink(idempotency_key));
    }
  }
  return [...starts, ...[...unplanned.values()].map((refused) => readStart(null, refused))].filter(Boolean);
}

/** What the store keeps of the messages with these links: the backend writes no refusal of one it holds already, so a later try got it there. */
function readTakenMessages(store, links) {
  const became = new Map();
  if (links.size === 0 || !["agent_turn_effects", "agent_queued_turns"].every((name) => hasTable(store, name))) return became;
  const keep = ({ session, id }, nextTry) => {
    // A message queued after its provider refused it in a running turn has a second ID.
    for (const own of new Set([id, id.replace(/-queued$/u, "")])) {
      const link = refusalLink(`send\0${session}\0${own}`);
      if (links.has(link)) became.set(link, nextTry);
    }
  };
  for (const queued of store.prepare("SELECT interaction_session_id AS session, client_message_id AS id FROM agent_queued_turns").iterate()) {
    keep(queued, "succeeded");
  }
  // The turn that took a message says more than the queue it waited in.
  for (const turn of store.prepare(`
    SELECT turn.interaction_session_id AS session, turn.client_message_id AS id, turn.state,
      turn.provider_receipt_json ->> '$.errorCode' AS error_code, queued.client_message_id IS NOT NULL AS was_queued
    FROM agent_turn_effects AS turn
    LEFT JOIN agent_queued_turns AS queued USING (interaction_session_id, client_message_id)
  `).iterate()) {
    if (turn.state === "accepted") keep(turn, "succeeded");
    else if (turn.state !== "failed" || turn.error_code === UNCONFIRMED) keep(turn, "unknown");
    // Else its provider refused it, maybe before the backend did.
    else if (turn.was_queued) keep(turn, "refused");
  }
  return became;
}

/** Refused messages as actions, each from its refusals in order. */
function readSends(store, sends) {
  const became = readTakenMessages(store, new Set(sends.map(([first]) => first.link).filter(Boolean)));
  return sends.map((refusals) => {
    const [first] = refusals;
    return {
      operation: "send", eligible: false, review: false, refusals: refusals.length,
      reason: first.error_code, release: first.release, askedBy: first.askedBy,
      nextTry: refusals.length > 1 ? "refused" : became.get(first.link) ?? "notObserved",
    };
  });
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

/** Account moves, restarts and wakes as actions: a retry the records link to a refused try belongs to its action. `older` finds a record from before the window by its ID. */
function transitionActions(transitions, older) {
  const byId = new Map(transitions.map((transition) => [transition.id, transition]));
  // An account move that replaces a failed wake or restart is also a request of its own.
  const retries = (later, earlier) => earlier.refused && !(later.operation === "account_move" && earlier.operation !== "account_move");
  const actions = [];
  for (const first of transitions) {
    if (first.operation === "sleep") continue;
    // One that can't be read may have been an earlier try.
    const earlier = first.predecessor && (byId.get(first.predecessor) ?? older(first.predecessor));
    if (first.predecessor && (!earlier || retries(first, earlier))) continue;
    const tries = [first];
    for (let next = byId.get(first.successor); next && !tries.includes(next) && retries(next, tries.at(-1));) {
      tries.push(next);
      next = byId.get(next.successor);
    }
    const second = byId.get(first.successor);
    let nextTry = first.successor ? "unknown" : "notObserved";
    if (second?.refused) nextTry = "refused";
    else if (second?.state === "committed") nextTry = "succeeded";
    actions.push({
      operation: first.operation,
      eligible: first.operation === "account_move",
      review: first.operation === "account_move" && first.refused,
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

function countAskedBy(blocked) {
  const count = (who) => blocked.filter((action) => action.askedBy === who).length;
  return { person: count("person"), agent: count("agent"), unknown: count(undefined) };
}

function summarize({ actions, sleeps, unreadable, since }) {
  const total = { blockedActions: 0, rawRefusals: 0, nextTry: noTries() };
  const rows = new Map();
  const blocked = actions.filter((action) => action.refusals > 0);
  for (const action of blocked) {
    const release = action.release ?? "unknown";
    const key = `${action.operation} ${action.reason} ${release}`;
    if (!rows.has(key)) {
      rows.set(key, {
        operation: action.operation, firstReason: action.reason, release,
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
    ...(since === undefined ? {} : { since: new Date(since).toISOString() }),
    coverage: "partial",
    gaps: [...Object.keys(GAPS), ...(unreadable > 0 ? [UNREADABLE] : [])],
    ...total,
    askedBy: countAskedBy(blocked),
    rows: [...rows.values()].sort((a, b) => b.blockedActions - a.blockedActions || b.rawRefusals - a.rawRefusals),
    uncertainOutcomes: actions.filter((action) => action.uncertain).length,
    sleep: {
      rawRefusals: keptAwake.length,
      continuingRefusals: new Set(keptAwake.map((sleep) => sleep.continuing)).size,
    },
    // Only reviewed evidence can call a block a mistake, so there is no rate yet.
    reliability: {
      eligible: actions.filter((action) => action.eligible).length,
      confirmedMistakes: 0,
      needsReview: blocked.filter((action) => action.review).length,
      rate: null,
    },
  };
}

/** The refusals of the last 30 days, or of those from `since` on, in the backend store at `storePath`. It never throws: what can't be read is `unavailable`. */
export async function inspectLocalRefusals({ storePath, since, now = Date.now(), timeout = 1_000 }) {
  const unavailable = (reason) => ({ schemaVersion: 1, windowDays: WINDOW_DAYS, coverage: "unavailable", gaps: [reason] });
  if (!existsSync(storePath)) return unavailable("no_store");
  let store;
  try {
    store = await openStoreReadOnly(storePath, { timeout });
    return inSnapshot(store, () => {
      if (!["agent_spawn_receipts", "agent_spawn_events", "agent_runtime_transitions"].every((name) => hasTable(store, name))) {
        return unavailable("unsupported_store");
      }
      const sinceMs = Math.max(now - WINDOW_DAYS * DAY_MS, since ?? 0);
      const read = store.prepare(`
        SELECT operation_id, agent_id, state, record_json FROM agent_runtime_transitions
        WHERE created_at_ms >= ? ORDER BY created_at_ms, operation_id
      `).all(sinceMs).map(readTransition);
      const transitions = read.filter(Boolean);
      const olderTransition = (id) => {
        const row = store.prepare("SELECT operation_id, agent_id, state, record_json FROM agent_runtime_transitions WHERE operation_id = ?").get(id);
        return row && readTransition(row);
      };
      const refused = readRefusals(storePath, sinceMs);
      return summarize({
        actions: [
          ...readStarts(store, sinceMs, refused), ...transitionActions(transitions, olderTransition),
          ...readSends(store, refused.sends),
        ],
        sleeps: transitions.filter((transition) => transition.operation === "sleep"),
        unreadable: read.length - transitions.length + refused.unreadable,
        since,
      });
    });
  } catch (error) {
    // SQLITE_BUSY and SQLITE_LOCKED, with their extended codes.
    if ([5, 6].includes(error?.errcode & 0xff)) return unavailable("store_locked");
    // This Node has no SQLite, or one that can't take the read-only URI yet.
    const noSqlite = ["ERR_UNKNOWN_BUILTIN_MODULE", "ERR_INVALID_ARG_TYPE"].includes(error?.code);
    return unavailable(noSqlite ? "sqlite_unavailable" : "store_unreadable");
  } finally {
    store?.close();
  }
}

function tries({ succeeded, refused, unknown, notObserved }) {
  return `${succeeded} succeeded, ${refused} refused, ${unknown} unknown, ${notObserved} not observed`;
}

export function formatRefusalLines(refusals) {
  if (!refusals) return [];
  const head = ["refusals:", `  window: last ${refusals.windowDays} days${refusals.since ? `, from ${refusals.since}` : ""}`, `  coverage: ${refusals.coverage}`];
  if (refusals.coverage === "unavailable") return [...head, `  reason: ${refusals.gaps.join(", ")}`];
  const { askedBy, reliability, rows, sleep } = refusals;
  return [
    ...head,
    "  not_recorded:",
    ...refusals.gaps.map((gap) => `    - ${gap}: ${GAPS[gap] ?? "some records can't be read"}`),
    `  blocked_actions: ${refusals.blockedActions} (${refusals.rawRefusals} refusals)`,
    `  next_try: ${tries(refusals.nextTry)}`,
    `  asked_by: ${askedBy.person} person, ${askedBy.agent} agent, ${askedBy.unknown} unknown`,
    ...rows.slice(0, TEXT_ROWS).map((row) => (
      `  - ${row.operation} ${row.firstReason}${row.release === "unknown" ? "" : ` (${row.release})`}: ${row.blockedActions} blocked; next try ${tries(row.nextTry)}`)),
    ...(rows.length > TEXT_ROWS ? [`  - ${rows.length - TEXT_ROWS} more with --json`] : []),
    `  uncertain_outcomes: ${refusals.uncertainOutcomes}`,
    `  sleep_refusals: ${sleep.continuingRefusals} (${sleep.rawRefusals} attempts)`,
    `  starts_and_account_moves: ${reliability.eligible}, ${reliability.needsReview} to review, ${reliability.confirmedMistakes} confirmed mistakes, rate ${reliability.rate ?? "unknown"}`,
  ];
}

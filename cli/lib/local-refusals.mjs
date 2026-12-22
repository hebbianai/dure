import { lstatSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

const DEFAULT_WINDOW_DAYS = 30;
const DAY_MS = 86_400_000;
const SAFE_REASON_TOKEN = /^[a-z][a-z0-9_.-]{0,63}$/;
const SAFE_RELEASE_VERSION =
  /^\d+\.\d+\.\d+(?:-[A-Za-z0-9.-]+)?(?:\+[A-Za-z0-9.-]+)?$/;
const READ_ONLY_GAPS = Object.freeze([
  "pre_admission_unrecorded",
  "retained_source_reason_unrecorded",
  "non_receipt_refusals_unrecorded",
]);

function normalizeReason(value) {
  if (typeof value !== "string") return "unknown";
  const trimmed = value.trim().toLowerCase();
  return SAFE_REASON_TOKEN.test(trimmed) ? trimmed : "unknown";
}

function normalizeRelease(value) {
  if (typeof value !== "string") return "unknown";
  return SAFE_RELEASE_VERSION.test(value) ? value : "unknown";
}

async function loadSqlite() {
  try {
    const mod = await import("node:sqlite");
    return typeof mod?.DatabaseSync === "function" ? mod.DatabaseSync : null;
  } catch {
    return null;
  }
}

function hasTable(store, name) {
  return (
    store
      .prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?")
      .get(name) !== undefined
  );
}

function emptyNextTry() {
  return { succeeded: 0, refused: 0, unknown: 0, notObserved: 0 };
}

function emptySummary({ windowDays, coverage, gaps, unreadable = 0 }) {
  return {
    schemaVersion: 1,
    windowDays,
    coverage,
    gaps: [...new Set(gaps)],
    blockedActions: 0,
    rawRefusals: 0,
    nextTry: emptyNextTry(),
    rows: [],
    automaticSleep: {
      blockedActions: 0,
      rawRefusals: 0,
      nextTry: emptyNextTry(),
    },
    reliability: {
      eligible: 0,
      confirmedMistakes: 0,
      needsReview: 0,
      rate: null,
    },
    ...(unreadable > 0 ? { unreadableRecords: unreadable } : {}),
  };
}

function classifySpawnOperations(store, sinceMs) {
  if (!hasTable(store, "agent_spawn_receipts")) {
    return { present: false, actions: [], eligible: 0, unreadable: 0 };
  }
  const hasEvents = hasTable(store, "agent_spawn_events");
  const receipts = store
    .prepare(
      `SELECT operation_id, state, receipt_json, created_at_ms, updated_at_ms
       FROM agent_spawn_receipts
       WHERE created_at_ms >= ?
       ORDER BY created_at_ms, operation_id`,
    )
    .all(sinceMs);

  const eventsByOp = new Map();
  let unreadable = 0;
  if (hasEvents && receipts.length > 0) {
    const events = store
      .prepare(
        `SELECT operation_id, sequence, body_json, recorded_at_ms
         FROM agent_spawn_events
         WHERE operation_id IN (
           SELECT operation_id FROM agent_spawn_receipts WHERE created_at_ms >= ?
         )
         ORDER BY operation_id, sequence`,
      )
      .all(sinceMs);
    for (const row of events) {
      let body;
      try {
        body = JSON.parse(row.body_json);
      } catch {
        unreadable += 1;
        continue;
      }
      if (!eventsByOp.has(row.operation_id)) {
        eventsByOp.set(row.operation_id, []);
      }
      eventsByOp.get(row.operation_id).push({
        sequence: row.sequence,
        body,
        recordedAtMs: row.recorded_at_ms,
      });
    }
  }

  const actions = [];
  let eligible = 0;
  for (const receipt of receipts) {
    let parsedReceipt = null;
    try {
      parsedReceipt = JSON.parse(receipt.receipt_json);
    } catch {
      unreadable += 1;
    }
    const events = eventsByOp.get(receipt.operation_id) ?? [];
    const hasStageWork = events.some(
      (event) =>
        event.body?.kind &&
        event.body.kind !== "planned",
    );
    const nonPreviewTerminal =
      receipt.state !== "applying" &&
      receipt.state !== "ready_to_succeed";
    // Preview alone creates a receipt with only a `planned` event and no stage
    // attempts; exclude it from both eligible starts and refusals.
    if (!hasStageWork && !nonPreviewTerminal) continue;

    eligible += 1;
    const refusalEvents = [];
    for (const event of events) {
      const kind = event.body?.kind;
      if (kind === "stage_failed") {
        refusalEvents.push({
          sequence: event.sequence,
          reason: normalizeReason(event.body.error_code),
        });
      } else if (kind === "terminated") {
        const lastIsFailure =
          refusalEvents.length > 0 &&
          refusalEvents[refusalEvents.length - 1].reason ===
            normalizeReason(event.body.error_code);
        if (!lastIsFailure) {
          refusalEvents.push({
            sequence: event.sequence,
            reason: normalizeReason(event.body.error_code),
          });
        }
      }
    }

    if (
      refusalEvents.length === 0 &&
      (receipt.state === "failed" ||
        receipt.state === "manual_intervention_required" ||
        receipt.state === "retry_required")
    ) {
      refusalEvents.push({
        sequence: Number.MAX_SAFE_INTEGER,
        reason: normalizeReason(
          parsedReceipt?.errorCode ?? parsedReceipt?.error_code,
        ),
      });
    }

    if (refusalEvents.length === 0) continue;

    const firstRefusal = refusalEvents[0];
    const eventsAfterFirst = events.filter(
      (event) => event.sequence > firstRefusal.sequence,
    );
    const nextRetryFailure = eventsAfterFirst.find(
      (event) =>
        event.body?.kind === "stage_failed" ||
        event.body?.kind === "terminated",
    );
    const nextRetrySuccess = eventsAfterFirst.find(
      (event) => event.body?.kind === "succeeded",
    );
    const retryStarted = eventsAfterFirst.some(
      (event) =>
        event.body?.kind === "retry_authorized" ||
        event.body?.kind === "stage_prepared",
    );

    let nextTry = "notObserved";
    if (nextRetryFailure) {
      nextTry = "refused";
    } else if (nextRetrySuccess || receipt.state === "succeeded") {
      nextTry = "succeeded";
    } else if (
      retryStarted ||
      receipt.state === "prompt_delivery_uncertain" ||
      receipt.state === "inspect_before_retry"
    ) {
      nextTry = "unknown";
    }

    actions.push({
      operation: "start",
      firstReason: firstRefusal.reason,
      release: normalizeRelease(parsedReceipt?.decidingRelease),
      rawRefusals: refusalEvents.length,
      nextTry,
      automaticSleep: false,
    });
  }

  return { present: true, actions, eligible, unreadable };
}

function loginKey(profile) {
  if (!profile || typeof profile !== "object") return null;
  if (profile.kind === "provider_default") return "provider_default";
  if (
    profile.kind === "credential_reference" &&
    typeof profile.reference_id === "string"
  ) {
    return `credential:${profile.reference_id}`;
  }
  return null;
}

function isAutomaticSleep(intent) {
  const policy = intent?.sourceStopPolicy;
  return (
    policy !== null &&
    typeof policy === "object" &&
    Object.prototype.hasOwnProperty.call(policy, "preserve_observed")
  );
}

function transitionOperation(intent) {
  if (isAutomaticSleep(intent)) return "automatic_sleep";
  const fromLogin = loginKey(intent?.source?.executionProfile);
  const toLogin = loginKey(intent?.targetExecutionProfile);
  const providerChanged =
    typeof intent?.targetProviderId === "string" &&
    intent.targetProviderId !== intent?.source?.providerId;
  const interactionChanged =
    typeof intent?.targetInteractionProfile === "string" &&
    intent.targetInteractionProfile !== intent?.source?.interactionProfile;
  if (fromLogin !== toLogin || providerChanged || interactionChanged) {
    return "move";
  }
  return "reopen";
}

function transitionRefusalReason(state, record) {
  if (record?.targetFailure && typeof record.targetFailure === "object") {
    return normalizeReason(record.targetFailure.kind);
  }
  if (state === "source_retained") return "unknown";
  return "unknown";
}

function isRefusalState(state) {
  return (
    state === "source_retained" ||
    state === "repair_required" ||
    state === "superseded"
  );
}

function classifyTransitionOperations(store, sinceMs) {
  if (!hasTable(store, "agent_runtime_transitions")) {
    return { present: false, actions: [], eligible: 0, unreadable: 0 };
  }
  const rows = store
    .prepare(
      `SELECT operation_id, state, record_json, created_at_ms, updated_at_ms
       FROM agent_runtime_transitions
       WHERE created_at_ms >= ?
       ORDER BY created_at_ms, operation_id`,
    )
    .all(sinceMs);

  let unreadable = 0;
  const parsedById = new Map();
  const ordered = [];
  for (const row of rows) {
    let record;
    try {
      record = JSON.parse(row.record_json);
    } catch {
      unreadable += 1;
      continue;
    }
    if (!record?.intent || typeof row.state !== "string") {
      unreadable += 1;
      continue;
    }
    const item = {
      operationId: row.operation_id,
      state: row.state,
      operation: transitionOperation(record.intent),
      predecessorId:
        typeof record.predecessorOperationId === "string"
          ? record.predecessorOperationId
          : null,
      supersededById:
        typeof record.supersededByOperationId === "string"
          ? record.supersededByOperationId
          : null,
      reason: isRefusalState(row.state)
        ? transitionRefusalReason(row.state, record)
        : null,
      release: normalizeRelease(record.decidingRelease),
    };
    parsedById.set(item.operationId, item);
    ordered.push(item);
  }

  // Build explicit retry chains using only recorded predecessor/superseded links
  // (never inferring retries from agent, text, or timing).
  const nextById = new Map();
  const hasPredecessor = new Set();
  for (const item of ordered) {
    if (item.predecessorId && parsedById.has(item.predecessorId)) {
      nextById.set(item.predecessorId, item.operationId);
      hasPredecessor.add(item.operationId);
    }
    if (item.supersededById && parsedById.has(item.supersededById)) {
      nextById.set(item.operationId, item.supersededById);
      hasPredecessor.add(item.supersededById);
    }
  }

  const visited = new Set();
  const actions = [];
  let eligible = 0;

  for (const root of ordered) {
    if (hasPredecessor.has(root.operationId) || visited.has(root.operationId)) {
      continue;
    }
    const chain = [];
    let cursor = root;
    while (cursor && !visited.has(cursor.operationId)) {
      visited.add(cursor.operationId);
      chain.push(cursor);
      const nextId = nextById.get(cursor.operationId);
      cursor = nextId ? parsedById.get(nextId) : null;
    }

    const op = chain[0].operation;
    if (op === "move") eligible += 1;

    const firstRefusalIndex = chain.findIndex((item) =>
      isRefusalState(item.state),
    );
    if (firstRefusalIndex === -1) continue;

    const rawRefusals = chain.filter((item) => isRefusalState(item.state)).length;
    const firstRefusal = chain[firstRefusalIndex];
    const nextItem = chain[firstRefusalIndex + 1] ?? null;

    let nextTry = "notObserved";
    if (nextItem) {
      if (nextItem.state === "committed") nextTry = "succeeded";
      else if (isRefusalState(nextItem.state)) nextTry = "refused";
      else nextTry = "unknown";
    }

    actions.push({
      operation: op,
      firstReason: firstRefusal.reason ?? "unknown",
      release: firstRefusal.release,
      rawRefusals,
      nextTry,
      automaticSleep: op === "automatic_sleep",
    });
  }

  return { present: true, actions, eligible, unreadable };
}

function aggregateSummary({ actions, eligible, unreadable, windowDays, gaps }) {
  const rowMap = new Map();
  const totalNextTry = emptyNextTry();
  const sleepSummary = {
    blockedActions: 0,
    rawRefusals: 0,
    nextTry: emptyNextTry(),
  };
  let blockedActions = 0;
  let rawRefusals = 0;
  let needsReview = 0;

  for (const action of actions) {
    if (action.automaticSleep) {
      sleepSummary.blockedActions += 1;
      sleepSummary.rawRefusals += action.rawRefusals;
      sleepSummary.nextTry[action.nextTry] += 1;
      continue;
    }
    blockedActions += 1;
    rawRefusals += action.rawRefusals;
    totalNextTry[action.nextTry] += 1;
    if (action.operation === "start" || action.operation === "move") {
      needsReview += 1;
    }
    const key = `${action.operation}\0${action.firstReason}\0${action.release}`;
    let row = rowMap.get(key);
    if (!row) {
      row = {
        operation: action.operation,
        firstReason: action.firstReason,
        release: action.release,
        blockedActions: 0,
        rawRefusals: 0,
        nextTry: emptyNextTry(),
      };
      rowMap.set(key, row);
    }
    row.blockedActions += 1;
    row.rawRefusals += action.rawRefusals;
    row.nextTry[action.nextTry] += 1;
  }

  const rows = [...rowMap.values()].sort(
    (left, right) =>
      right.blockedActions - left.blockedActions ||
      right.rawRefusals - left.rawRefusals ||
      left.operation.localeCompare(right.operation) ||
      left.firstReason.localeCompare(right.firstReason) ||
      left.release.localeCompare(right.release),
  );

  return {
    schemaVersion: 1,
    windowDays,
    coverage: "partial",
    gaps: [...new Set(gaps)],
    blockedActions,
    rawRefusals,
    nextTry: totalNextTry,
    rows,
    automaticSleep: sleepSummary,
    reliability: {
      eligible,
      confirmedMistakes: 0,
      needsReview,
      rate: null,
    },
    ...(unreadable > 0 ? { unreadableRecords: unreadable } : {}),
  };
}

/**
 * Read-only local refusal summary from an existing backend SQLite store.
 * Opens the store with `mode=ro` in a single read transaction, never creates or
 * migrates files, never starts a backend, and degrades gracefully when SQLite
 * or tables are unavailable or locked.
 */
export async function inspectLocalRefusals({
  storePath,
  windowDays = DEFAULT_WINDOW_DAYS,
  now = Date.now(),
  timeoutMs = 1_000,
  loadSqliteImpl = loadSqlite,
} = {}) {
  const days =
    Number.isInteger(windowDays) && windowDays >= 1 && windowDays <= 90
      ? windowDays
      : DEFAULT_WINDOW_DAYS;
  if (typeof storePath !== "string" || storePath.length === 0) {
    return emptySummary({
      windowDays: days,
      coverage: "unavailable",
      gaps: ["store_missing"],
    });
  }
  try {
    const stat = lstatSync(storePath);
    if (!stat.isFile()) {
      return emptySummary({
        windowDays: days,
        coverage: "unavailable",
        gaps: ["store_missing"],
      });
    }
  } catch {
    return emptySummary({
      windowDays: days,
      coverage: "unavailable",
      gaps: ["store_missing"],
    });
  }

  const DatabaseSync = await loadSqliteImpl();
  if (!DatabaseSync) {
    return emptySummary({
      windowDays: days,
      coverage: "unavailable",
      gaps: ["sqlite_unavailable"],
    });
  }

  const url = pathToFileURL(resolve(storePath));
  url.searchParams.set("mode", "ro");
  let store = null;
  try {
    store = new DatabaseSync(url, { readOnly: true, timeout: timeoutMs });
    store.exec("BEGIN");
    let spawns;
    let transitions;
    try {
      const sinceMs = Math.max(0, now - days * DAY_MS);
      spawns = classifySpawnOperations(store, sinceMs);
      transitions = classifyTransitionOperations(store, sinceMs);
    } finally {
      try {
        store.exec("COMMIT");
      } catch {}
    }

    if (!spawns.present && !transitions.present) {
      return emptySummary({
        windowDays: days,
        coverage: "unavailable",
        gaps: ["store_unsupported_schema"],
      });
    }

    const gaps = [...READ_ONLY_GAPS];
    if (!spawns.present) gaps.push("spawn_receipts_table_missing");
    if (!transitions.present) gaps.push("runtime_transitions_table_missing");
    const unreadable = spawns.unreadable + transitions.unreadable;
    if (unreadable > 0) gaps.push("unreadable_records_skipped");

    return aggregateSummary({
      actions: [...spawns.actions, ...transitions.actions],
      eligible: spawns.eligible + transitions.eligible,
      unreadable,
      windowDays: days,
      gaps,
    });
  } catch (error) {
    const message = String(error?.message ?? "").toLowerCase();
    const gap =
      message.includes("locked") || message.includes("busy")
        ? "store_locked"
        : "store_unreadable";
    return emptySummary({
      windowDays: days,
      coverage: "unavailable",
      gaps: [gap],
    });
  } finally {
    try {
      store?.close();
    } catch {}
  }
}

export function formatRefusalLines(refusals) {
  if (!refusals) return [];
  const next = refusals.nextTry ?? emptyNextTry();
  const lines = [
    "refusals:",
    `  window_days: ${refusals.windowDays}`,
    `  coverage: ${refusals.coverage}`,
    `  blocked_actions: ${refusals.blockedActions}`,
    `  raw_refusals: ${refusals.rawRefusals}`,
    `  next_try: succeeded=${next.succeeded} refused=${next.refused} unknown=${next.unknown} not_observed=${next.notObserved}`,
    ...(refusals.automaticSleep && refusals.automaticSleep.blockedActions > 0
      ? [
          `  automatic_sleep: blocked_actions=${refusals.automaticSleep.blockedActions} raw_refusals=${refusals.automaticSleep.rawRefusals}`,
        ]
      : []),
    ...(refusals.reliability
      ? [
          `  reliability: eligible=${refusals.reliability.eligible} confirmed_mistakes=${refusals.reliability.confirmedMistakes} needs_review=${refusals.reliability.needsReview} rate=${refusals.reliability.rate ?? "unknown"}`,
        ]
      : []),
    ...(Array.isArray(refusals.gaps) && refusals.gaps.length > 0
      ? [`  gaps: ${refusals.gaps.join(",")}`]
      : []),
    ...(Array.isArray(refusals.rows)
      ? refusals.rows.map(
          (row) =>
            `  - ${row.operation} ${row.firstReason} (${row.release}): blocked=${row.blockedActions} raw=${row.rawRefusals} next_try=${row.nextTry.succeeded}/${row.nextTry.refused}/${row.nextTry.unknown}/${row.nextTry.notObserved}`,
        )
      : []),
  ];
  return lines;
}

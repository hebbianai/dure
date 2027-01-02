// Single owner for a sender's per-message delivery timeline (queued, woke,
// read) and wake classification across terminal inbox, Chat, resting,
// untracked terminal, and remote client-outbox sends (#5711).
import { ageText } from "./age-text.mjs";

const INTENTIONAL_WAKE_REASONS = new Set(["batched_until_digest", "quiet_until_next_wake"]);
const CARRIED_BY_ANOTHER_WAKE = new Set([
  "superseded_by_repeat", "superseded_by_replacement", "earlier_wake_unread", "withdrawn",
]);

const validMs = (value) => (Number.isSafeInteger(value) && value >= 0 ? value : null);
const receiptOf = (entry) => (entry && typeof entry === "object" ? entry.delivery ?? entry : null);

export const intentionalWakeReason = (reason) => INTENTIONAL_WAKE_REASONS.has(reason);
export const carriedWakeReason = (reason) => CARRIED_BY_ANOTHER_WAKE.has(reason);

function deliveryObserved(entry, receipt) {
  return validMs(entry?.observedAtMs) !== null || receipt?.state === "observed" || receipt?.state === "acknowledged";
}

function wakeSummaryFrom(wake) {
  const atMs = validMs(wake?.updatedAtMs);
  const reasonCode = typeof wake?.reasonCode === "string" && wake.reasonCode.length > 0 ? wake.reasonCode : null;
  if (!wake || wake.state === "pending") return { state: "pending", atMs, reasonCode };
  if (wake.state === "triggered") return { state: "triggered", atMs, reasonCode: null };
  if (wake.state === "uncertain") return { state: "uncertain", atMs, reasonCode };
  if (wake.state === "queued_until_next_turn") {
    return { state: intentionalWakeReason(reasonCode) ? "held" : "queued", atMs, reasonCode };
  }
  return { state: "uncertain", atMs, reasonCode };
}

/** Classifies the authoritative wake state of durable inbox `deliveries`.
 * Accepts both raw `DeliveryReceipt` entries (from `open`) and
 * `InteractionDeliveryProgress` entries (from `progress`). Returns null only
 * when `deliveries` has no entries. */
export function classifyWake(deliveries) {
  if (!Array.isArray(deliveries) || deliveries.length === 0) return null;
  const entries = deliveries
    .map((entry) => ({ entry, receipt: receiptOf(entry) }))
    .filter(({ receipt }) => receipt && typeof receipt === "object");
  if (entries.length === 0) return null;

  const unread = entries.filter(({ entry, receipt }) => !deliveryObserved(entry, receipt));
  const candidates = (unread.length > 0 ? unread : entries).map(({ receipt }) => wakeSummaryFrom(receipt.wake));

  if (unread.length === 0) {
    const triggered = candidates.filter((wake) => wake.state === "triggered");
    if (triggered.length > 0) {
      const latestAtMs = triggered.map((wake) => wake.atMs).filter((ms) => ms !== null);
      return { state: "triggered", atMs: latestAtMs.length ? Math.max(...latestAtMs) : null, reasonCode: null };
    }
    return candidates[0];
  }

  // Among unread deliveries, surface the most actionable non-triggered wake first.
  for (const priority of ["uncertain", "queued", "held", "pending", "triggered"]) {
    const found = candidates.find((wake) => wake.state === priority);
    if (found) return found;
  }
  return candidates[0];
}

function withUnreadMetrics(timeline, { nowMs, unreadLimitMs } = {}) {
  const limit = Number.isSafeInteger(unreadLimitMs) && unreadLimitMs > 0 ? unreadLimitMs : undefined;
  const activeUnread = timeline.stage === "queued" || timeline.stage === "woke";
  if (!activeUnread) {
    return limit === undefined ? timeline : { ...timeline, unreadLimitMs: limit, overdue: false };
  }
  const unreadMs = timeline.queuedAtMs !== null && Number.isSafeInteger(nowMs)
    ? Math.max(0, nowMs - timeline.queuedAtMs)
    : undefined;
  return {
    ...timeline,
    ...(unreadMs === undefined ? {} : { unreadMs }),
    ...(limit === undefined ? {} : { unreadLimitMs: limit, overdue: unreadMs !== undefined && unreadMs >= limit }),
  };
}

/** Per-message delivery timeline for `dure send` (`dure.send/v1`). */
export function sendTimeline(input) {
  const receipt = input?.receipt;
  if (receipt?.kind === "durable_message") {
    const deliveries = Array.isArray(receipt.deliveries) ? receipt.deliveries : [];
    const wake = classifyWake(deliveries) ?? { state: "pending", atMs: null, reasonCode: null };
    const queuedTimes = deliveries.map((entry) => validMs(entry?.queuedAtMs)).filter((ms) => ms !== null);
    const queuedAtMs = queuedTimes.length > 0 ? Math.min(...queuedTimes) : validMs(input?.acceptedAtMs);
    const observedTimes = deliveries.map((entry) => validMs(entry?.observedAtMs)).filter((ms) => ms !== null);
    const acknowledgedTimes = deliveries.map((entry) => validMs(entry?.acknowledgedAtMs)).filter((ms) => ms !== null);
    const allObserved = deliveries.length > 0 && deliveries.every((entry) => deliveryObserved(entry, receiptOf(entry)));
    const allAcknowledged = deliveries.length > 0 && deliveries.every((entry) =>
      validMs(entry?.acknowledgedAtMs) !== null || receiptOf(entry)?.state === "acknowledged");
    const readAtMs = allObserved && observedTimes.length > 0 ? Math.max(...observedTimes) : null;
    const acknowledgedAtMs = allAcknowledged && acknowledgedTimes.length > 0 ? Math.max(...acknowledgedTimes) : null;
    const wokeAtMs = wake.state === "triggered" ? wake.atMs : null;
    const stage = allAcknowledged ? "acknowledged"
      : allObserved ? "read"
      : wake.state === "triggered" ? "woke" : "queued";
    return { stage, queuedAtMs, wake, wokeAtMs, readAtMs, acknowledgedAtMs };
  }
  if (receipt?.kind === "structured_chat") {
    if (receipt.delivery === "drafted") {
      return {
        stage: "drafted", queuedAtMs: null,
        wake: { state: "untracked", atMs: null, reasonCode: "draft_not_submitted" },
        wokeAtMs: null, readAtMs: null, acknowledgedAtMs: null,
      };
    }
    const queuedAtMs = validMs(input?.sentAtMs);
    const wokeAtMs = validMs(input?.wokeAtMs) ?? queuedAtMs;
    if (receipt.delivery === "queued") {
      const reasonCode = receipt.wait?.kind ?? (input?.providerGone ? "provider_not_running" : null);
      return {
        stage: "queued", queuedAtMs,
        wake: { state: "queued", atMs: queuedAtMs, reasonCode },
        wokeAtMs: null, readAtMs: null, acknowledgedAtMs: null,
      };
    }
    if (receipt.wait?.kind === "not_taken_up") {
      return {
        stage: "queued", queuedAtMs,
        wake: { state: "held", atMs: wokeAtMs, reasonCode: "not_taken_up" },
        wokeAtMs: null, readAtMs: null, acknowledgedAtMs: null,
      };
    }
    return {
      stage: "woke", queuedAtMs,
      wake: { state: "triggered", atMs: wokeAtMs, reasonCode: null },
      wokeAtMs, readAtMs: null, acknowledgedAtMs: null,
    };
  }
  if (receipt?.kind === "resting_agent") {
    const first = input?.firstPrompt;
    if (first?.state === "held") {
      return {
        stage: "queued", queuedAtMs: null,
        wake: { state: "queued", atMs: null, reasonCode: "first_prompt_held" },
        wokeAtMs: null, readAtMs: null, acknowledgedAtMs: null,
      };
    }
    if (first?.state === "let_go" || first?.state === "unknown") {
      return {
        stage: "unknown", queuedAtMs: null,
        wake: { state: "uncertain", atMs: null, reasonCode: first.reason ?? first.state },
        wokeAtMs: null, readAtMs: null, acknowledgedAtMs: null,
      };
    }
    return {
      stage: "woke", queuedAtMs: null,
      wake: { state: "triggered", atMs: null, reasonCode: null },
      wokeAtMs: null, readAtMs: null, acknowledgedAtMs: null,
    };
  }
  return {
    stage: "untracked", queuedAtMs: null,
    wake: { state: "untracked", atMs: null, reasonCode: null },
    wokeAtMs: null, readAtMs: null, acknowledgedAtMs: null,
  };
}

/** Per-message delivery timeline for `dure wait --message` on a terminal inbox. */
export function trackedMessageTimeline(receipt, { nowMs = Date.now(), unreadLimitMs } = {}) {
  const deliveries = Array.isArray(receipt?.deliveries) ? receipt.deliveries : [];
  const wake = classifyWake(deliveries) ?? { state: "pending", atMs: null, reasonCode: null };
  const queuedTimes = deliveries.map((entry) => validMs(entry?.queuedAtMs)).filter((ms) => ms !== null);
  const queuedAtMs = queuedTimes.length > 0 ? Math.min(...queuedTimes) : validMs(receipt?.acceptedAtMs);
  const observedTimes = deliveries.map((entry) => validMs(entry?.observedAtMs)).filter((ms) => ms !== null);
  const acknowledgedTimes = deliveries.map((entry) => validMs(entry?.acknowledgedAtMs)).filter((ms) => ms !== null);
  const allObserved = receipt?.observed === true || (deliveries.length > 0 && observedTimes.length === deliveries.length);
  const allAcknowledged = receipt?.acknowledged === true || (deliveries.length > 0 && acknowledgedTimes.length === deliveries.length);
  const readAtMs = allObserved ? (observedTimes.length > 0 ? Math.max(...observedTimes) : null) : null;
  const acknowledgedAtMs = allAcknowledged ? (acknowledgedTimes.length > 0 ? Math.max(...acknowledgedTimes) : null) : null;
  const wokeAtMs = wake.state === "triggered" ? wake.atMs : null;
  const stage = allAcknowledged ? "acknowledged"
    : allObserved ? "read"
    : wake.state === "triggered" ? "woke" : "queued";
  return withUnreadMetrics(
    { stage, queuedAtMs, wake, wokeAtMs, readAtMs, acknowledgedAtMs },
    { nowMs, unreadLimitMs },
  );
}

/** Per-message delivery timeline for `dure wait --message` on a Chat agent. */
export function chatMessageTimeline(observation, tracking, { nowMs = Date.now(), unreadLimitMs } = {}) {
  const prev = observation?.timeline;
  const queuedAtMs = validMs(observation?.queuedAtMs) ?? validMs(prev?.queuedAtMs) ?? validMs(tracking?.sentAtMs);
  const wokeAtMs = validMs(observation?.wokeAtMs)
    ?? validMs(prev?.wokeAtMs)
    ?? (prev?.wake?.state && prev.wake.state !== "pending" ? validMs(prev.wake.atMs) : null);
  const readAtMs = observation?.state === "taken_up"
    ? (validMs(observation?.readAtMs) ?? validMs(prev?.readAtMs) ?? validMs(nowMs))
    : null;
  let wake;
  let stage;
  switch (observation?.state) {
    case "taken_up":
      stage = "read";
      wake = { state: "triggered", atMs: wokeAtMs ?? queuedAtMs, reasonCode: null };
      break;
    case "reached":
      stage = "woke";
      wake = { state: "triggered", atMs: wokeAtMs ?? queuedAtMs, reasonCode: null };
      break;
    case "held":
      stage = "queued";
      wake = { state: "held", atMs: wokeAtMs ?? queuedAtMs, reasonCode: observation.wait?.kind ?? "provider_held" };
      break;
    case "reaching":
      stage = "queued";
      wake = { state: "pending", atMs: queuedAtMs, reasonCode: null };
      break;
    case "queued":
      stage = "queued";
      wake = {
        state: "queued", atMs: queuedAtMs,
        reasonCode: observation.wait?.kind ?? observation.reason ?? (observation.login ? "login_required" : null),
      };
      break;
    case "dropped":
      stage = "dropped";
      wake = { state: "unavailable", atMs: null, reasonCode: observation.reason ?? "dropped" };
      break;
    default:
      stage = "unknown";
      wake = { state: "uncertain", atMs: wokeAtMs, reasonCode: observation?.turnEnd ?? observation?.state ?? null };
      break;
  }
  return withUnreadMetrics(
    { stage, queuedAtMs, wake, wokeAtMs: wake.state === "triggered" ? (wokeAtMs ?? queuedAtMs) : null, readAtMs, acknowledgedAtMs: null },
    { nowMs, unreadLimitMs },
  );
}

/** Per-message outbox timeline for `dure send --to-client` and `--status`.
 * Preserves the cross-host trust boundary (#1799/#5558): the remote backend
 * reports outbox queuing and handoff, never recipient wake or read state. */
export function toClientTimeline(entry, { nowMs } = {}) {
  const queuedAtMs = validMs(entry?.createdAtMs);
  const settledAtMs = validMs(entry?.settledAtMs);
  const rawState = entry?.state;
  const stage = rawState === "queued" || rawState === "waiting" ? "queued"
    : rawState === "delivered" ? "delivered" : "not_delivered";
  const deliveredAtMs = stage === "delivered" ? settledAtMs : null;
  const wake = { state: "unavailable", atMs: null, reasonCode: "remote_outbox_boundary" };
  return withUnreadMetrics(
    { stage, queuedAtMs, deliveredAtMs, wake, wokeAtMs: null, readAtMs: null, acknowledgedAtMs: null },
    { nowMs },
  );
}

function durationLabel(ms) {
  if (!Number.isSafeInteger(ms) || ms < 0) return "";
  if (ms < 1_000) return "<1s";
  return ageText(0, ms);
}

function whenPart(label, atMs, nowMs) {
  if (atMs === null || !Number.isSafeInteger(nowMs)) return label;
  const elapsed = Math.max(0, nowMs - atMs);
  return elapsed < 1_000 ? `${label} just now` : `${label} ${ageText(atMs, nowMs)} ago`;
}

/** Formats one concise human-readable timeline line:
 * `queued 3m ago · woke 3m ago · read 2m ago` or
 * `queued 18m ago · wake waiting (hmux_input_draft_pending) · unread (18m, over 15m limit)`. */
export function formatDeliveryTimeline(timeline, { nowMs = Date.now() } = {}) {
  if (!timeline || typeof timeline !== "object") return "";
  if (timeline.stage === "untracked") return "untracked (written to PTY; use --track for wake and read status)";
  if (timeline.stage === "drafted") return "drafted (not submitted)";

  const parts = [];
  if (timeline.queuedAtMs !== null || timeline.stage !== "unknown") {
    parts.push(whenPart("queued", timeline.queuedAtMs, nowMs));
  }

  if ("deliveredAtMs" in timeline) {
    if (timeline.stage === "delivered") {
      parts.push(whenPart("delivered to computer", timeline.deliveredAtMs, nowMs));
      parts.push("read not disclosed across host");
    } else if (timeline.stage === "not_delivered") {
      parts.push("not delivered");
    } else {
      parts.push("waiting for computer to read outbox");
    }
    return parts.join(" · ");
  }

  const wake = timeline.wake;
  const reason = wake?.reasonCode ? ` (${wake.reasonCode})` : "";
  if (wake?.state === "triggered") {
    parts.push(whenPart("woke", timeline.wokeAtMs, nowMs));
  } else if (wake?.state === "held") {
    parts.push(`wake held${reason}`);
  } else if (wake?.state === "queued") {
    parts.push(`wake waiting${reason}`);
  } else if (wake?.state === "uncertain") {
    parts.push(`wake uncertain${reason}`);
  } else if (wake?.state === "pending") {
    parts.push("wake pending");
  } else if (wake?.state === "unavailable") {
    parts.push(`wake unavailable${reason}`);
  }

  if (timeline.stage === "acknowledged") {
    parts.push(whenPart("acknowledged", timeline.acknowledgedAtMs ?? timeline.readAtMs, nowMs));
  } else if (timeline.stage === "read") {
    parts.push(whenPart("read", timeline.readAtMs, nowMs));
  } else if (timeline.stage === "dropped") {
    parts.push(`dropped${reason}`);
  } else if (timeline.stage === "unknown") {
    parts.push("outcome unknown");
  } else {
    const age = timeline.unreadMs !== undefined ? durationLabel(timeline.unreadMs) : "";
    const limit = timeline.overdue && timeline.unreadLimitMs ? `, over ${durationLabel(timeline.unreadLimitMs)} limit` : "";
    parts.push(age ? `unread (${age}${limit})` : "unread");
  }
  return parts.join(" · ");
}

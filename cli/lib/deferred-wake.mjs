import { carriedWakeReason, classifyWake, intentionalWakeReason } from "./delivery-timeline.mjs";

export function batchDuration(ms) {
  if (!ms) return "off";
  if (ms % 3600000 === 0) return `${ms / 3600000} h`;
  return ms % 60000 === 0 ? `${ms / 60000} min` : `${ms / 1000} s`;
}

export const intentionalWake = intentionalWakeReason;

// Why a wake waits, by the backend's typed reason, and what ends the wait.
const WAKE_WAITS = {
  hmux_input_draft_pending:
    "The target has unsubmitted input at its prompt, so no wake prompt was written yet. Dure retries the wake for up to 24 hours once that input is submitted or erased; the message stays in the inbox.",
  hmux_input_held_at_limit:
    "The target's last turn stopped at its provider's usage limit, which this machine's usage readings show has not reset, so its Host holds the wake prompt instead of spending it on a turn that would stop the same way. Dure retries the wake once the limit resets, someone types into the target's terminal or its conversation continues, and for up to 24 hours after that; the message stays in the inbox.",
  superseded_by_repeat:
    "The same Agent sent this message again before the target read it. The newer copy carries the wake; this one stays in the inbox and is read with it.",
  superseded_by_replacement:
    "The same Agent sent a newer message with the same --replaces key before the target read this one. The newer message carries the wake; this one stays in the inbox and is read with it.",
  provider_wake_signed_out:
    "The target is signed out: its provider account's sign-in expired, so no wake prompt was written yet. Dure retries the wake for up to 24 hours once it signs in again or account recovery moves it to another account; the message stays in the inbox.",
  // Only from a backend of 0.3.68 or older.
  provider_wake_awaits_first_turn:
    "The target is an Antigravity agent that hasn't run a turn since it started, as after a restart: agy doesn't tell Dure when its prompt is ready, and a startup question such as whether to trust the folder can be on screen, so no wake prompt is written and nothing is typed. The message stays in the inbox and waits for the agent's next turn: once it has run one, Dure writes the wake prompt, for up to 24 hours after the message was sent.",
  earlier_wake_unread:
    "An earlier wake prompt to the target was not read yet, and the inbox read it starts returns this message too, so this message gets no wake prompt of its own. Dure writes one only if that read leaves this message unread, or once the earlier wake has gone unread for two minutes; the message stays in the inbox.",
};
const NOT_READY =
  "The target's prompt was not taking input, so no wake prompt was written yet: a turn was running, a question, an approval or a dialog was open, or what a person's Enter opened there (such as a /model list) may still have been on screen, or the agent has not shown since it started that its prompt is ready. Dure retries the wake for up to 24 hours. A provider that takes input during a turn, such as Claude Code, gets it at its next step once nothing is open; any other once it is idle or a person interrupts its turn with Esc. The message stays in the inbox.";
const WAKE_UNCERTAIN_MESSAGE =
  "The wake prompt's outcome is uncertain: the Host may have written it, so do not resend. Check the target or track with dure wait --message.";
const WAKE_UNCERTAIN_MCP_MESSAGE =
  "The wake prompt's outcome is uncertain: the Host may have written it, so do not resend. Check the target or inspect interaction progress.";
const WAKE_PENDING_MESSAGE =
  "The message is stored in the inbox, and its wake state has not settled yet. Track with dure wait --message; do not resend.";
const WAKE_PENDING_MCP_MESSAGE =
  "Stored in the inbox, and its wake state has not settled yet; do not resend.";

export const LIMIT_MENU_WAKE_REASON = "hmux_input_limit_menu";

function formatLimitMenuClock(ms, nowMs = Date.now()) {
  const at = new Date(ms);
  const now = new Date(nowMs);
  const sameYear = at.getFullYear() === now.getFullYear();
  const sameDay = sameYear && at.getMonth() === now.getMonth() && at.getDate() === now.getDate();
  const options = sameDay
    ? { hour: "numeric", minute: "2-digit" }
    : sameYear
      ? { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" }
      : { year: "numeric", month: "short", day: "numeric", hour: "numeric", minute: "2-digit" };
  return new Intl.DateTimeFormat("en-US", options).format(at).replaceAll("\u202f", " ");
}

/** Formats the sender-facing wait line while Antigravity's limit menu is open. */
export function formatLimitMenuWait(limitResetsAtMs, nowMs = Date.now()) {
  if (Number.isSafeInteger(limitResetsAtMs) && limitResetsAtMs > nowMs) {
    return `Waits until Antigravity's limit menu is closed (the limit resets at ${formatLimitMenuClock(limitResetsAtMs, nowMs)})`;
  }
  return "Waits until Antigravity's limit menu is closed";
}

function queuedWakes(deliveries) {
  return Array.isArray(deliveries)
    ? deliveries.filter((delivery) => delivery?.wake?.state === "queued_until_next_turn")
    : [];
}

/** Explains a wake the Host did not confirm writing: deferred, held for
 * digest/quiet, uncertain, or still pending/missing. Returns null when no
 * unread deliveries are present or the wake was triggered. */
export function deferredWake(
  deliveries,
  { limitResetsAtMs = null, nowMs = Date.now(), name = "the recipient", batchMs, waiting, trackHint = true, includeMissingWake = true } = {},
) {
  const unread = Array.isArray(deliveries)
    ? deliveries.filter((entry) => {
      const receipt = entry?.delivery ?? entry;
      if (!includeMissingWake && !receipt?.wake) return false;
      return entry?.observedAtMs == null && receipt?.state !== "observed" && receipt?.state !== "acknowledged";
    })
    : [];
  const wake = classifyWake(unread);
  if (!wake || wake.state === "triggered") return null;
  if (wake.state === "uncertain") {
    // Not a refusal: wake_uncertain
    return { reason: "wake_uncertain", wakeReasonCode: wake.reasonCode, message: trackHint ? WAKE_UNCERTAIN_MESSAGE : WAKE_UNCERTAIN_MCP_MESSAGE };
  }
  if (wake.state === "pending") {
    return { reason: "wake_pending", wakeReasonCode: wake.reasonCode, message: trackHint ? WAKE_PENDING_MESSAGE : WAKE_PENDING_MCP_MESSAGE };
  }
  if (intentionalWake(wake.reasonCode)) {
    const within = batchMs ? `, within ${batchDuration(batchMs)}` : "";
    const message = wake.reasonCode === "quiet_until_next_wake"
      ? `Kept in ${name}'s inbox without waking it; ${name} reads it when it next works.`
      : waiting ? `Held for ${name}'s digest${within}.` : `${name} gets it in its next digest${within}.`;
    return { reason: "wake_deferred", wakeReasonCode: wake.reasonCode, message };
  }
  if (wake.reasonCode === LIMIT_MENU_WAKE_REASON) {
    return {
      reason: "wake_deferred",
      wakeReasonCode: LIMIT_MENU_WAKE_REASON,
      ...(Number.isSafeInteger(limitResetsAtMs) && limitResetsAtMs > nowMs ? { limitResetsAtMs } : {}),
      message: formatLimitMenuWait(limitResetsAtMs, nowMs),
    };
  }
  return {
    reason: "wake_deferred",
    wakeReasonCode: wake.reasonCode ?? null,
    message: Object.hasOwn(WAKE_WAITS, wake.reasonCode) ? WAKE_WAITS[wake.reasonCode] : NOT_READY,
  };
}

/** Explains, to the Session reading its own inbox, why some of the messages it
 * reads have no wake line yet and what ends that wait: its prompt was not taking
 * input when they arrived, as NOT_READY tells their sender. A message another
 * wake carries needs no wake line of its own, so it is not counted. */
export function inboxReadWakeNotice(deliveries) {
  const queued = queuedWakes(deliveries).filter((delivery) => !intentionalWake(delivery.wake.reasonCode) && !carriedWakeReason(delivery.wake.reasonCode)).length;
  if (queued === 0) return undefined;
  const messages = queued === 1 ? "1 of these messages has" : `${queued} of these messages have`;
  return `${messages} no wake line yet (wake.state queued_until_next_turn): this Session's prompt was not taking input when it arrived. A question, an approval, a dialog, what a person's Enter opened (such as a /model list) or unsent text at the prompt (hmux_input_draft_pending) holds a wake on any provider, and a running turn holds it on a provider that takes no input during a turn; hmux_agent_prompt_runtime_changed can mean any of these but the unsent text. Nothing is lost. A message you acknowledge gets no wake line; any other gets one once the prompt takes input: at the next step on a provider that takes input during a turn, such as Claude Code, otherwise at the idle prompt. On a provider that waits for its idle prompt, read the inbox between steps of a long turn; limit: 1 is enough to see whether anything waits.`;
}

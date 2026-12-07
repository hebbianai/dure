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
};
const NOT_READY =
  "The target's prompt was not taking input, so no wake prompt was written yet: a turn was running, or a question, an approval or a dialog was open. Dure retries the wake for up to 24 hours. A provider that takes input during a turn, such as Claude Code, gets it at its next step once nothing is open; any other once it is idle or a person interrupts its turn with Esc. The message stays in the inbox.";

function queuedWakes(deliveries) {
  return Array.isArray(deliveries)
    ? deliveries.filter((delivery) => delivery?.wake?.state === "queued_until_next_turn")
    : [];
}

/** Explains a wake the Host did not write yet, from the receipt's typed wake
 * state. The backend retries the wake prompt; the message itself is never resent. */
export function deferredWake(deliveries) {
  const wake = queuedWakes(deliveries)[0]?.wake;
  if (!wake) return null;
  return {
    reason: "wake_deferred",
    wakeReasonCode: wake.reasonCode ?? null,
    message: Object.hasOwn(WAKE_WAITS, wake.reasonCode) ? WAKE_WAITS[wake.reasonCode] : NOT_READY,
  };
}

/** Explains, to the Session reading its own inbox, why some of the messages it
 * reads have no wake line yet and what ends that wait: its prompt was not taking
 * input when they arrived, as NOT_READY tells their sender. */
export function inboxReadWakeNotice(deliveries) {
  const queued = queuedWakes(deliveries).length;
  if (queued === 0) return undefined;
  const messages = queued === 1 ? "1 of these messages has" : `${queued} of these messages have`;
  return `${messages} no wake line yet (wake.state queued_until_next_turn): this Session's prompt was not taking input when it arrived. A question, an approval, a dialog or unsent text at the prompt (hmux_input_draft_pending) holds a wake on any provider, and a running turn (hmux_agent_prompt_runtime_changed) holds it on a provider that takes no input during a turn. Nothing is lost. A message you acknowledge gets no wake line; any other gets one once the prompt takes input: at the next step on a provider that takes input during a turn, such as Claude Code, otherwise at the idle prompt. On a provider that waits for its idle prompt, read the inbox between steps of a long turn; limit: 1 is enough to see whether anything waits.`;
}

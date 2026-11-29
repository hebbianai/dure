// Why a wake waits, by the backend's typed reason, and what ends the wait.
const WAKE_WAITS = {
  hmux_input_draft_pending:
    "The target has unsubmitted input at its prompt, so no wake prompt was written yet. Dure retries the wake for up to 24 hours once that input is submitted or erased; the message stays in the inbox.",
  hmux_input_held_at_limit:
    "The target's last turn stopped at its provider's usage or rate limit, so its Host holds the wake prompt instead of spending it on a turn that would stop the same way. Dure retries the wake for up to 24 hours once the conversation continues: a person sends the target input, or account recovery moves the conversation or continues it after the limit resets; the message stays in the inbox.",
  provider_wake_signed_out:
    "The target is signed out: its provider account's sign-in expired, so no wake prompt was written yet. Dure retries the wake for up to 24 hours once it signs in again or account recovery moves it to another account; the message stays in the inbox.",
};
const NOT_IDLE =
  "The target was not idle at its prompt, so no wake prompt was written yet. Dure retries the wake for up to 24 hours once it is idle or a person interrupts its turn with Esc; the message stays in the inbox.";

/** Explains a wake the Host did not write yet, from the receipt's typed wake
 * state. The backend retries the wake prompt; the message itself is never resent. */
export function deferredWake(deliveries) {
  const wake = Array.isArray(deliveries)
    ? deliveries.find((delivery) => delivery?.wake?.state === "queued_until_next_turn")?.wake
    : undefined;
  if (!wake) return null;
  return {
    reason: "wake_deferred",
    wakeReasonCode: wake.reasonCode ?? null,
    message: Object.hasOwn(WAKE_WAITS, wake.reasonCode) ? WAKE_WAITS[wake.reasonCode] : NOT_IDLE,
  };
}

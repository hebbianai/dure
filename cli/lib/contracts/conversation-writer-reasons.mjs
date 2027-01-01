import { isHmuxOpaqueId } from "./protocol-identity.mjs";

/** Every `reasonCode` the backend gives on `agent_runtime_source_retained`
 * when a switch kept its session because another session holds the
 * conversation (#2880): Hmux lets one session write a conversation, so the
 * switch's new session could not start. Both a holder Hmux confirmed and one
 * whose release the backend could not see give it. The CLI and the app word
 * each one, and a Rust test reads this file. */
export const CONVERSATION_WRITER_REASONS = Object.freeze([
  "hmux_managed_conversation_writer_conflict",
]);

/** The same hold on a wake, whether reported by inspection or a refusal.
 * Only an Hmux session ID can enter the sentence, never remote text. */
export function heldWake(sessionId) {
  if (!isHmuxOpaqueId(sessionId)) return undefined;
  const [code] = CONVERSATION_WRITER_REASONS;
  return { code, sessionId,
    message: `Session ${sessionId} holds this conversation. When its work is done, stop that session ` +
      "and keep the conversation so this Agent can wake." };
}

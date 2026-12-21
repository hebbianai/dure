/** Every `reasonCode` the backend gives on `agent_runtime_source_retained`
 * when a switch kept its session because another session holds the
 * conversation (#2880): Hmux lets one session write a conversation, so the
 * switch's new session could not start. Both a holder Hmux confirmed and one
 * whose release the backend could not see give it. The CLI and the app word
 * each one, and a Rust test reads this file. */
export const CONVERSATION_WRITER_REASONS = Object.freeze([
  "hmux_managed_conversation_writer_conflict",
]);

/** Every `reasonCode` the backend gives on `agent_runtime_source_retained`
 * when a switch kept its session because another session holds the
 * conversation (#2880): Hmux lets one session write a conversation, so the
 * switch's new session could not start. The first is a holder Hmux confirmed,
 * the second one the backend could not rule out. The CLI words each one, and
 * a Rust test reads this file. */
export const CONVERSATION_WRITER_REASONS = Object.freeze([
  "hmux_managed_conversation_writer_conflict",
  "agent_runtime_conversation_writer_unknown",
]);

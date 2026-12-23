/** Rust `ConversationRefusal`: why the computer answered without a transcript or did not write a prompt. */
export type ConversationRefusal =
  | "session_not_found"
  | "remote_unsupported"
  | "unsupported_runtime"
  | "conversation_unknown"
  | "transcript_unavailable"
  | "not_idle"
  | "attention_pending"
  | "identity_changed"
  | "input_draft_pending"
  | "invalid_request"
  | "attention_changed"
  | "probe_timeout"
  | "unavailable"
  | "rate_limited"
  /** The person has not allowed this phone to answer for them yet. */
  | "phone_not_allowed"
  | "unknown";

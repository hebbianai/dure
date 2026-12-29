/**
 * What a chat-owned agent's conversation shows now, as the paired computer
 * sends it (Rust `AgentChatTimeline`, `dure_hub_protocol::agent_chat`, #562).
 */

import type { AgentChatItem } from "./agentChatItemWire";
import type { AgentChatPending } from "./agentChatPendingWire";

/** Rust `AgentChatRefusal`: why the computer did not answer a chat-owned agent's request. */
export type AgentChatRefusal =
  | "agent_not_found"
  | "conversation_changed"
  | "remote_unsupported"
  | "invalid_request"
  | "turn_changed"
  | "not_running"
  | "request_not_found"
  | "runtime_unavailable"
  | "rejected"
  | "unavailable"
  | "unknown";

/**
 * The conversation's latest turn failed at this status row and nothing has
 * started since. `user_input`: the person's message that opened it, whole,
 * which the phone may send again. Absent unless the turn, as shown here,
 * holds only that message: the agent had not begun. Absent too while
 * anything waits in the queue.
 */
export interface AgentChatLatestFailure {
  sequence: number;
  user_input?: string | null;
}

/** Details and the newest Chat page share the same provider reading. */
export interface AgentChatContext {
  provider_id: string;
  context_usage?: unknown;
}

export interface AgentChatTimeline extends AgentChatContext {
  items: AgentChatItem[];
  /** Older rows exist: read them with this as `before`. */
  older?: number | null;
  history_complete: boolean;
  /** The newest timeline position. */
  latest: number;
  /**
   * The running turn. `held`: the agent has not taken up its own message yet.
   * `cannot_stop`: its provider refuses every Stop. Missing from older computers.
   */
  turn?: { turn_id: string; held?: boolean; cannot_stop?: boolean } | null;
  /** Missing from older computers. */
  latest_failure?: AgentChatLatestFailure | null;
  /** What the agent is writing in the running turn. */
  live_text?: string | null;
  pending: AgentChatPending[];
  queued: { preview: string; notice?: unknown }[];
}

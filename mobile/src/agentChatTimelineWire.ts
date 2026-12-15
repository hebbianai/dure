/**
 * What a chat-owned agent's conversation shows now, as the paired computer
 * sends it (Rust `AgentChatTimeline`, `dure_hub_protocol::agent_chat`, #562).
 */

import type { AgentChatItem } from "./agentChatItemWire";
import type { AgentChatPending } from "./agentChatPendingWire";

export interface AgentChatTimeline {
  provider_id: string;
  items: AgentChatItem[];
  /** Older rows exist: read them with this as `before`. */
  older?: number | null;
  history_complete: boolean;
  /** The newest timeline position. */
  latest: number;
  /** The running turn. `held`: the agent has not taken up its own message yet. */
  turn?: { turn_id: string; held?: boolean } | null;
  /**
   * The conversation's latest turn failed at this status row and nothing has
   * started since. Missing from older computers.
   */
  latest_failure?: { sequence: number } | null;
  /** What the agent is writing in the running turn. */
  live_text?: string | null;
  pending: AgentChatPending[];
  queued: { preview: string }[];
}

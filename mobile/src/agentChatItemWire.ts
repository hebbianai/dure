/**
 * The rows of a chat-owned agent's conversation, as the paired computer
 * sends them (Rust `AgentChatItem`, `dure_hub_protocol::agent_chat`, #562),
 * oldest first.
 */

/**
 * One row. `held`: a person's message the agent has not taken up yet (newest
 * page only). `client_message_id`: the prompt a person's message or a
 * summary belongs to (`agentChat.shownItems`).
 */
export type AgentChatItem =
  | {
      kind: "message";
      sequence: number;
      role: "user" | "agent";
      text: string;
      truncated?: boolean;
      held?: boolean;
      client_message_id?: string | null;
    }
  /** A tool call, by name and state only: its input never leaves the computer. */
  | { kind: "tool"; sequence: number; name: string; state: "running" | "completed" | "failed" | "canceled" | "unknown" }
  | { kind: "status"; sequence: number; state: "turn_failed" | "turn_canceled" | "session_failed" | "session_exited" | "unknown" }
  | { kind: "error"; sequence: number; message: string }
  /**
   * A compaction, one folded row nobody said: its Markdown (none when the
   * provider kept it), whether the provider did it by itself, the command
   * typed for it (the message of its id that it stands in for), and when.
   */
  | {
      kind: "conversation_summary";
      sequence: number;
      text?: string;
      truncated?: boolean;
      automatic?: boolean;
      command?: string | null;
      client_message_id?: string | null;
      at_ms?: number | null;
    }
  /** A kind of row a later computer sends. */
  | { kind: "unknown" };

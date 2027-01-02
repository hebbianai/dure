/**
 * The rows of a chat-owned agent's conversation, as the paired computer
 * sends them (Rust `AgentChatItem`, `dure_hub_protocol::agent_chat`, #562),
 * oldest first.
 */

type BranchSeenBy = "private" | "internal" | "public" | "unknown";

/**
 * One row. `held`: a person's message the agent has not taken up yet (newest
 * page only). `client_message_id`: the prompt a person's message or a
 * summary belongs to (`agentChat.shownItems`). `notice`: Dure's notice a
 * message is, drawn as the desktop draws it rather than as the person's.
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
      /** Dure's notice the message is, read by `chatItemNotice`; absent
       * from older computers. */
      notice?: unknown;
    }
  /** A tool call, by name and state only: its input never leaves the computer. */
  | { kind: "tool"; sequence: number; name: string; state: "running" | "completed" | "failed" | "canceled" | "unknown" }
  /**
   * A turn or session that ended other than by completing. A failed turn's
   * `reason` is the computer's `AgentTurnFailureReasonV1` token, and
   * `client_message_id` names its prompt, under which its
   * `turn_failure_cause` and its provider's words come. Both are absent from
   * older computers.
   */
  | {
      kind: "status";
      sequence: number;
      state: "turn_failed" | "turn_canceled" | "session_failed" | "session_exited" | "unknown";
      reason?: string | null;
      client_message_id?: string | null;
    }
  /** `code` (`provider_assistant_error`: the provider's own words about a failed turn) and `client_message_id` are absent from older computers. */
  | { kind: "error"; sequence: number; message: string; code?: string | null; client_message_id?: string | null }
  /** What a failed turn's provider reported about it: its class, the failed request's HTTP status and the runtime version it required. */
  | {
      kind: "turn_failure_cause";
      sequence: number;
      client_message_id?: string | null;
      error?: string | null;
      status?: number | null;
      required_runtime_version?: string | null;
    }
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
  /**
   * The hooks the agent's provider doesn't run from here on, because nobody
   * has approved them: only the newest such row is true, and one with a
   * `count` of 0 says there are none any more (`agentChat.shownItems`).
   * `hooks` holds the first of them.
   */
  | {
      kind: "skipped_hooks";
      sequence: number;
      count: number;
      hooks?: readonly { event: string; source: string; reason: string }[];
    }
  /**
   * Where a cloud agent's turn left its changes, and in which branch
   * (`cloudChanges.ts`). While they are `waiting` in the cloud, `seen_by`
   * says who would see that branch.
   */
  | {
      kind: "cloud_changes";
      sequence: number;
      place: "waiting" | "here" | "not_fetched" | "different" | "checked_out" | "own_commits" | "unknown";
      branch: string;
      seen_by?: BranchSeenBy | null;
      /** Only full commit IDs cross, up to three. Older computers omit this. */
      address_warning?: { repository: BranchSeenBy; count: number; commits: readonly string[] };
    }
  /**
   * The person deleted the message `client_message_id`. It draws nothing of
   * its own: that message reads as deleted among the rows the chat holds
   * (`agentChat.deletedMessages`), and comes without its words from then on,
   * with such a row right after it under the same `sequence`.
   * `unconfirmed`: it stands where the computer had said that the message's
   * delivery could not be confirmed.
   */
  | { kind: "message_deleted"; sequence: number; client_message_id: string; unconfirmed?: boolean }
  /** A kind of row a later computer sends. */
  | { kind: "unknown" };

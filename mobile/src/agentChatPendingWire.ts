/**
 * What a chat-owned agent waits for the person to answer, as the paired
 * computer sends it (`dure_hub_protocol::agent_chat`, #562): a permission
 * request with what it asks to run, or questions and their choices.
 */

export interface AgentChatQuestion {
  /** The key of this question's answer. */
  id: string;
  question: string;
  header?: string | null;
  options: { label: string; description?: string | null }[];
  multi_select: boolean;
  allow_other: boolean;
  is_secret: boolean;
}

/** Rust `AgentChatPending`: a request waiting for the person. */
export type AgentChatPending =
  | {
      request_id: string;
      kind: "permission";
      tool_name?: string | null;
      display_name?: string | null;
      /** What it asks to run, bounded. Absent from an older computer. */
      summary?: string | null;
      /** The names and the summary say everything the person would allow. */
      whole?: boolean;
      /** How long Allow holds, such as `turn`. Without it, for this once. */
      allow_scope?: string | null;
    }
  | { request_id: string; kind: "question"; questions: AgentChatQuestion[] }
  | { request_id: string; kind: "unknown" };

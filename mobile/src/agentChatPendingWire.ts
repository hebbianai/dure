/**
 * What a chat-owned agent waits for the person to answer, as the paired
 * computer sends it (`dure_hub_protocol::agent_chat`, #562): a permission
 * request with what it asks to run, questions and their choices, or a
 * connector to reconnect.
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

/** Rust `AgentChatFile`: a file a request changes, where the computer says it is. */
export interface AgentChatFile {
  path: string;
  /** `add`, `update` or `delete`, or what a later computer adds. */
  change: string;
  moved_to?: string | null;
  /** Where a link in the path leads. */
  target?: string | null;
  /** It is, or ends up, outside the working folder, or nobody can tell. */
  outside_workspace?: boolean;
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
      /** The files it changes, those outside the working folder first. */
      files?: AgentChatFile[];
      /** How many more there are. */
      more_files?: number;
      /** `whole`, once the card shows the files outside the working folder. */
      whole_with_files?: boolean;
    }
  | { request_id: string; kind: "question"; questions: AgentChatQuestion[] }
  | {
      request_id: string;
      kind: "reconnect";
      connector: string;
      /** Why it is needed, in the provider's words. */
      message?: string | null;
      /** The page it is done on, from outside Dure (`parsePendingReconnect`). */
      url: string;
    }
  | { request_id: string; kind: "unknown" };

/** The phone's answer to a pending request. */
export type AgentChatAnswer =
  /** `shown`: with Allow, how long it holds as the card named it. `files`: it showed those outside (`dure_hub_protocol::allow`). */
  | { kind: "permission"; allow: boolean; shown?: { scope: string; files?: true } }
  | { kind: "question"; answers: Record<string, string> }
  /** Whether the person reconnected the connector, or declined to. */
  | { kind: "reconnect"; reconnected: boolean };

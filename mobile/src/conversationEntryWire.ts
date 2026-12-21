/**
 * The messages of an agent's conversation, as the paired computer or a
 * server's gateway sends them (Rust `ConversationEntry`,
 * `dure_hub_protocol::conversation`), oldest first, and the tool calls
 * between them (Rust `ConversationTool`).
 */

/** One message. */
export interface ConversationEntry {
  role: "user" | "agent";
  /** What was said; for a `summary`, the command the person typed for it, if any. */
  text: string;
  /** The computer cut a very long message. */
  truncated?: boolean;
  /**
   * The images the person attached, by their place in the transcript. Only a
   * computer that answers `hubConversationImage` names them.
   */
  images?: ConversationImage[];
  /** The provider compacted the conversation here: drawn as its folded row (`chatSummaryRow.ts`). */
  summary?: ConversationSummary | null;
  /** The pictures the person attached as files, by their reference line's place (#1749). */
  attachments?: Pick<ConversationImage, "record" | "index">[];
  /**
   * Dure wrote this message, which the provider records as the person's: an
   * inbox wake is drawn as its row (`chatInboxWakeRow.ts`). A kind this phone
   * doesn't know shows the text, as an older computer's entry without one does.
   */
  origin?: ConversationOrigin | null;
}

/** Rust `ConversationOrigin`: what wrote a message the person did not. */
type ConversationOrigin = InboxWake | { kind: "unknown" };

/**
 * Rust `InboxWake`: Dure woke the agent to read its inbox. `messages` is how
 * many its prompt stands for; `told` the ones the computer names, none where
 * it keeps no inbox or no longer has them.
 */
export interface InboxWake {
  kind: "inbox_wake";
  messages: number;
  told?: InboxMessage[];
}

/** Rust `InboxMessage`: who sent one message, as the computer recorded it, its title and its text. */
export interface InboxMessage {
  interaction_id: string;
  agent_id?: string;
  /** The computer's name for that Agent, while it still has it. */
  agent_name?: string;
  label?: string;
  remote?: { profile_id: string; agent_id: string; name?: string };
  framed?: boolean;
  title: string;
  text: string;
  /** The computer cut the text to fit the entry. */
  truncated?: boolean;
}

/** Rust `ConversationSummary`: the summary as Markdown, and what led to it. */
export interface ConversationSummary {
  text?: string;
  truncated?: boolean;
  automatic?: boolean;
  at_ms?: number | null;
}

/** Rust `ConversationImage`: the `index`th image of the record at byte `record`. */
export interface ConversationImage {
  record: number;
  index: number;
  /** Empty when the provider named none. */
  media_type?: string;
  /** Decoded; 0 for an image the transcript does not hold inline. */
  byte_size?: number;
  width?: number;
  height?: number;
  /** The `[Image #N]` token that stands for it in the entry's text. */
  paste_id?: number;
  /** A picture attached as a file: `index` is its reference line's place (#1749). */
  attached?: true;
  /** What the phone calls a picture attached as a file (`ChatFile.label`); never sent. */
  label?: string;
  /** The id of a file that came with a message (`talkFiles.ts`), which names it wherever it is kept; never sent. */
  file?: string;
}

/**
 * Rust `ConversationTool`: one tool call between the messages, by name and
 * state only; its input and output stay on the computer (#2015). Checked
 * where the chat reads it (`chatTools.ts`).
 */
interface ConversationTool {
  /** How many of the answer's entries come before it. */
  after_entries: number;
  id: string;
  name: string;
  state: string;
}

/** Rust `ConversationToolResult`: how a call an earlier answer holds ended. */
interface ConversationToolResult {
  id: string;
  state: string;
}

/** The tool calls a transcript answer carries beside its entries. */
export interface ConversationToolsWire {
  /** The tool calls between the entries; absent from older computers and servers. */
  tools?: ConversationTool[];
  /** In an `appended` answer: how calls the answers before it hold ended. */
  tool_results?: ConversationToolResult[];
}

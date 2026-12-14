/**
 * The messages of an agent's conversation, as the paired computer or a
 * server's gateway sends them (Rust `ConversationEntry`,
 * `dure_hub_protocol::conversation`), oldest first.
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
}

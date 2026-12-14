/**
 * Rust `ConversationImage`: the `index`th image of the record at byte
 * `record`. A picture the person attached as a file (`attached`, #1749) is
 * named by its reference line's place instead, and carries nothing else.
 */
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
  /** A picture attached as a file: `index` is its reference line's place. */
  attached?: true;
  /** What the phone calls a picture attached as a file (`ChatFile.label`); never sent. */
  label?: string;
}

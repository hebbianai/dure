export interface PromptAttachmentReference {
  readonly path: string;
  readonly fileName: string;
  /** The backend put it on the agent's computer for a message sent in Work;
   * the composer did not save it. */
  readonly received?: true;
}
/** Whether a file attached to a message shows as a thumbnail, by its name. */
export function isShownImageFile(fileName: string): boolean;
export function buildPromptWithAttachments(text: string, attachmentPaths: readonly string[]): string;
export function splitPromptAttachments(text: string): {
  readonly body: string;
  readonly attachments: readonly PromptAttachmentReference[];
  readonly replyTo?: WorkMessageReplyQuote;
};
/** What `text` says to a person: the message alone, where `text` is Dure's
 * notice of a cut turn that gives the message again, and the words of each,
 * a blank line between two, where it gives more than one. */
export function withoutCutNotice(text: string): string;
/** The messages `text` gives again, each as it was first given, where `text`
 * is Dure's notice of a cut turn; `text` alone otherwise. */
export function cutNoticeMessages(text: string): string[];

/** The excerpt recorded for a Work reply, or a reply without an excerpt. */
export type WorkMessageReplyQuote =
  | { readonly whose: "agent" | "user" | "other"; readonly words: string }
  | { readonly whose: "unknown"; readonly words: null };

/** A message the person wrote in Work, in its parts. */
export interface WorkMessageParts {
  /** All that stands before the person's words. */
  readonly instructions: string;
  readonly words: string;
  readonly attachments: readonly PromptAttachmentReference[];
  /** The lines of the files that could not be put on the agent's computer. */
  readonly missing: readonly string[];
  /** The message this Work reply quotes, when it answers one. */
  readonly replyTo?: WorkMessageReplyQuote;
}
export function openWorkMessage(text: string): WorkMessageParts | undefined;
export function writeWorkMessage(
  message: Pick<WorkMessageParts, "instructions" | "words" | "missing"> & { readonly paths: readonly string[] },
): string;

/** Every form of the instructions Dure has written around a message the person
 * wrote in Work. */
export declare const WORK_MESSAGE_FORMS: readonly string[];

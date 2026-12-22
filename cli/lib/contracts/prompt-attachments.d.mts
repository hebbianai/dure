export interface PromptAttachmentReference {
  readonly path: string;
  readonly fileName: string;
  /** The backend put it on the agent's computer for a message sent in Work;
   * the composer did not save it. */
  readonly received?: true;
}
export function buildPromptWithAttachments(text: string, attachmentPaths: readonly string[]): string;
export function splitPromptAttachments(text: string): { readonly body: string; readonly attachments: readonly PromptAttachmentReference[] };

/** A message the person wrote in Work, in its parts. */
export interface WorkMessageParts {
  /** All that stands before the person's words. */
  readonly instructions: string;
  readonly words: string;
  readonly attachments: readonly PromptAttachmentReference[];
  /** The lines of the files that could not be put on the agent's computer. */
  readonly missing: readonly string[];
}
export function openWorkMessage(text: string): WorkMessageParts | undefined;
export function writeWorkMessage(
  message: Pick<WorkMessageParts, "instructions" | "words" | "missing"> & { readonly paths: readonly string[] },
): string;

/** Every form of the instructions Dure has written around a message the person
 * wrote in Work. */
export declare const WORK_MESSAGE_FORMS: readonly string[];

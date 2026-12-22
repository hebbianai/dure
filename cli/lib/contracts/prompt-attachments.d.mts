export interface PromptAttachmentReference {
  readonly path: string;
  readonly fileName: string;
  /** The backend put it on the agent's computer for a message sent in Work;
   * the composer did not save it. */
  readonly received?: true;
}
export function buildPromptWithAttachments(text: string, attachmentPaths: readonly string[]): string;
export function splitPromptAttachments(text: string): { readonly body: string; readonly attachments: readonly PromptAttachmentReference[] };

/** Every form of the instructions Dure has written around a message the person
 * wrote in Work. */
export declare const WORK_MESSAGE_FORMS: readonly string[];

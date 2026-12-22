export interface PromptAttachmentReference {
  readonly path: string;
  readonly fileName: string;
  /** The backend put it on the agent's computer for a message sent in Work;
   * the composer did not save it. */
  readonly received?: true;
}
export function buildPromptWithAttachments(text: string, attachmentPaths: readonly string[]): string;
export function splitPromptAttachments(text: string): { readonly body: string; readonly attachments: readonly PromptAttachmentReference[] };

/** A compaction's summary as a reader shows it (dure-app
 * `AgentConversationSummaryV1`). */
export interface ConversationSummaryBody {
  readonly type: "conversation_summary";
  /** Empty when the provider kept the summary to itself. */
  readonly markdown: string;
  /** What set the compaction off; absent when the provider doesn't say. */
  readonly trigger?: "manual" | "auto";
  /** The command the person typed for it. */
  readonly command?: string;
}

export function readConversationSummary<Body extends { readonly type: string }>(
  body: Body,
): Body | ConversationSummaryBody;

/** A command the person typed, when they told it more than its name. */
export function commandWithInstructions(
  command: string | undefined,
): string | undefined;

/** The fields of a timeline row's item the rule reads. */
export interface SummarizedPromptItem {
  readonly clientMessageId: string | null;
  readonly body: {
    readonly type: string;
    readonly role?: string;
    readonly markdown?: string;
    readonly command?: string;
  };
}

export function summarizedPrompt(
  rows: readonly { readonly item: SummarizedPromptItem }[],
): (item: SummarizedPromptItem) => boolean;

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

/** The fields of a timeline row the rule reads. */
export interface SummarizedPromptRow {
  readonly item: {
    readonly clientMessageId: string | null;
    readonly body: { readonly type: string; readonly command?: string };
  };
}

export function summarizedPrompts(rows: readonly SummarizedPromptRow[]): ReadonlySet<string>;

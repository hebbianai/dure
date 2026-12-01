/** The fields of an `agent_conversation.read` timeline row the rule reads. */
export interface PromptTakeUpRow {
  readonly item: {
    readonly turnId: string | null;
    readonly clientMessageId: string | null;
    readonly body: { readonly type: string };
  };
}

export function waitingPrompts(page: {
  readonly rows: readonly PromptTakeUpRow[];
  readonly activeTurn: { readonly turnId: string; readonly clientMessageId: string } | null;
}): ReadonlySet<string>;

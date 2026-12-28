/** The fields of an `agent_conversation.read` timeline row the rule reads. */
export interface InputShownOnceRow {
  readonly item: {
    readonly itemId: string;
    readonly turnId?: string | null;
    readonly clientMessageId?: string | null;
    readonly body: { readonly type: string };
  };
}

/** A page that shows once the input it holds under two IDs. */
export interface InputShownOnce<Row> {
  rows: readonly Row[];
  /** Item IDs of the failure rows that say "its message was queued again",
   * each with how many messages of its turn were. Such a row stands for the
   * turn's start and for those messages. */
  queuedAgainRows: ReadonlyMap<string, number>;
}

/** The first ID of input that waits, or waited, under the second ID `id`. */
export function firstId(id: string): string | undefined;

/** `rows` without the input a later row or the queue shows; `queued` is the
 * input that waits in the conversation's queue. */
export function showInputOnce<Row extends InputShownOnceRow>(
  rows: readonly Row[],
  queued: readonly { readonly clientMessageId: string }[],
): InputShownOnce<Row>;

/** The rows of `rows` that `showInputOnce` leaves out for a reader that shows
 * no queue: a copy counts there once a row of its own is among `rows`. */
export function inputTakenAgain<Row extends InputShownOnceRow>(rows: readonly Row[]): ReadonlySet<Row>;

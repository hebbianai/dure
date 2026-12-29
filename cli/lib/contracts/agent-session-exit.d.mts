/** Whether the lost answer of a cloud turn came after Dure asked for it, or
 * won't. */
export type LostAnswer = "arrived" | "missed";

/** The fields of an `agent_conversation.read` timeline row `lostAnswer` reads. */
export interface LostAnswerRow {
  readonly item: {
    readonly itemId: string;
    readonly turnId?: string | null;
    readonly clientMessageId?: string | null;
    readonly body: { readonly type: string };
  };
}

export function cloudContactLost(body: unknown): { reason: string; cause: string; causeCode: "restarted" | "unrecorded" | "unconfirmed" | undefined; resumable: boolean; followed: boolean } | undefined;
export const cloudContactLostEnglish: Readonly<{
  said: string;
  restarted: string;
  unrecorded: string;
  unconfirmed: string;
  check: string;
  followed: string;
  answered: string;
  startNew: string;
}>;
export function lostAnswer<Row extends LostAnswerRow>(
  journal: readonly Row[],
  lost: Row,
): LostAnswer | undefined;
export function sessionExitReason(detail: string | null | undefined): string | null;
export const sessionExitEnglish: Readonly<Record<string, string>>;
export function sessionExitCopy(reason: string | null | undefined): string | undefined;
export function observedProviderExit(page: unknown): { itemId: string; reason: string | null } | undefined;
export function parkedLaunchReason(reason: string | null | undefined): { provider: string; detail?: string } | undefined;

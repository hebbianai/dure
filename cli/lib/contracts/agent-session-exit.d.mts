export function cloudContactLost(body: unknown): { reason: string; cause: string; causeCode: "restarted" | "unrecorded" | "unconfirmed" | undefined; resumable: boolean; followed: boolean } | undefined;
export function sessionExitReason(detail: string | null | undefined): string | null;
export const sessionExitEnglish: Readonly<Record<string, string>>;
export function sessionExitCopy(reason: string | null | undefined): string | undefined;
export function observedProviderExit(page: unknown): { itemId: string; reason: string | null } | undefined;
export function parkedLaunchReason(reason: string | null | undefined): { provider: string; detail?: string } | undefined;

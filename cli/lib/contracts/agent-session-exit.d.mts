export function presentClientExit<T>(item: { body: T; turnId: string | null; clientMessageId: string | null }): T | { type: "error"; code: string; message: string };
export function sessionExitReason(detail: string | null | undefined): string | null;
export const sessionExitEnglish: Readonly<Record<string, string>>;
export function sessionExitCopy(reason: string | null | undefined): string | undefined;
export function observedProviderExit(page: unknown): { itemId: string; reason: string | null } | undefined;
export function parkedLaunchReason(reason: string | null | undefined): { provider: string; detail?: string } | undefined;

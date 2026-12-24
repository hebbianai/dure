export function sessionExitReason(detail: string | null | undefined): string | null;
export function observedProviderExit(page: unknown): { itemId: string; reason: string | null } | undefined;
export function parkedLaunchReason(reason: string | null | undefined): { provider: string; detail?: string } | undefined;

import { usageRefresh, type UsageRecentReport } from "@/lib/ipc";
import type { UsageRefreshProvider } from "@/lib/usage/recentUsageClient";
import { prepareUsageRefresh } from "@/lib/usage/usageRefreshPreparation";
import type { AccountProfile } from "@/types";

export interface ProviderUsageRefreshSnapshot {
	readonly fiveHours: UsageRecentReport;
	readonly twentyFourHours: UsageRecentReport;
}

type ProviderUsageRefreshListener = (
	snapshot: ProviderUsageRefreshSnapshot,
) => void;

const listeners = new Set<ProviderUsageRefreshListener>();

/** Subscribes to usage refreshes triggered outside a view's own hook (such as
 * a provider sign-in pane closing successfully). */
export function subscribeProviderUsageRefresh(
	listener: ProviderUsageRefreshListener,
): () => void {
	listeners.add(listener);
	return () => {
		listeners.delete(listener);
	};
}

/** Syncs the provider's account catalog, runs an immediate usage check, and
 * notifies mounted usage readers with the resulting 5h/24h snapshots. */
export async function refreshProviderUsage(
	provider: UsageRefreshProvider,
	accounts: readonly AccountProfile[],
): Promise<ProviderUsageRefreshSnapshot> {
	const preparation = prepareUsageRefresh(provider, accounts);
	if (preparation) await preparation;
	const next = await usageRefresh(provider);
	const snapshot: ProviderUsageRefreshSnapshot = {
		fiveHours: next.fiveHours,
		twentyFourHours: next.twentyFourHours,
	};
	for (const listener of listeners) listener(snapshot);
	return snapshot;
}

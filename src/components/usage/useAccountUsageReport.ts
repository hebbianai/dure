import { useEffect, useState } from "react";
import { type UsageRecentReport, usageRecent } from "@/lib/ipc";
import { refreshWhenBehind } from "@/lib/usage/accountReadingsBehind";
import { supportsProviderAccountMeter } from "@/lib/usage/accountUsageMeter";
import type { Provider } from "@/types";

/** Read the existing shared snapshot only when a supported local menu opens,
 * and the report the account usage check makes again when the readings are
 * behind its schedule. No new collector, cache or polling loop. */
export function useAccountUsageReport(provider: Provider, enabled: boolean) {
	const [snapshot, setSnapshot] = useState<{
		provider: Provider;
		report: UsageRecentReport;
	} | null>(null);
	useEffect(() => {
		setSnapshot(null);
		if (!enabled || !supportsProviderAccountMeter(provider)) return;
		let current = true;
		const show = (report: UsageRecentReport) => {
			if (current) setSnapshot({ provider, report });
		};
		// Usage is advisory; account selection remains available on failure.
		void usageRecent(5)
			.then(show, () => {})
			.then(async () => {
				if (!current) return;
				const next = await refreshWhenBehind(provider);
				if (next) show(next);
			})
			.catch(() => {});
		return () => {
			current = false;
		};
	}, [provider, enabled]);
	return enabled && snapshot?.provider === provider ? snapshot.report : null;
}

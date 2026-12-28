// Shared recent-usage polling — UsageBadge and settings > stats read the same
// source (usage_recent) on the same 2-minute cadence. Extracted from the
// duplicated effect in UsageBadge.tsx / StatsPage.tsx: if each screen polled
// with its own copy, one screen could drift when only the other was updated.
import { useEffect, useRef, useState } from "react";
import {
	accountUsageProfilesSync,
	type ClaudeCollectorState,
	claudeCollectorStatus,
	type UsageRecentReport,
	usageRecent,
	usageRefresh,
} from "@/lib/ipc";
import {
	clearMaintenanceLaneInterval,
	setMaintenanceLaneInterval,
} from "@/lib/scheduling/maintenanceLaneInterval";
import { accountReadingsBehind } from "@/lib/usage/accountReadingsBehind";
import { accountUsageProfiles } from "@/lib/usage/accountUsageProfiles";
import { subscribeProviderUsageRefresh } from "@/lib/usage/providerUsageRefresh";
import type { UsageRefreshProvider } from "@/lib/usage/recentUsageClient";
import { prepareUsageRefresh } from "@/lib/usage/usageRefreshPreparation";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import type { AccountProfile } from "@/types";

/** 5h/24h usage windows plus the Claude collector state, refreshed every
 *  2 minutes. `setCollector` stays exposed because the install flows differ
 *  per screen (the badge shows an error dialog, settings stays silent), so
 *  installs live at the call sites. A view that starts showing account
 *  readings can call `checkWhenBehind`. The installed list only reads the
 *  account snapshot, without updating the catalog. */
export function useRecentUsage(accounts: readonly AccountProfile[], accountsOnly = false) {
	const [u5, setU5] = useState<UsageRecentReport | null>(null);
	const [u24, setU24] = useState<UsageRecentReport | null>(null);
	const [collector, setCollector] = useState<ClaudeCollectorState | null>(null);
	const [refreshing, setRefreshing] = useState<UsageRefreshProvider | null>(
		null,
	);
	const [refreshError, setRefreshError] = useState<UsageRefreshProvider | null>(
		null,
	);
	// A refresh that showed the last check of this computer's backend, which
	// checks that provider's accounts and could not be asked to now. Whether
	// it has checked them yet is the readings', which go on as it checks.
	const [showedLast, setShowedLast] = useState<UsageRefreshProvider | null>(
		null,
	);
	const refresh = useRef<(provider: UsageRefreshProvider) => Promise<void>>(
		async () => {},
	);
	const checkWhenBehind = useRef<
		(providers: readonly UsageRefreshProvider[]) => Promise<void>
	>(async () => {});

	useEffect(() => {
		let stop = false;
		// The refresh this effect runs, if any; one at a time.
		let running: Promise<void> | null = null;
		setRefreshing(null);
		setRefreshError(null);
		setShowedLast(null);
		const load = () => {
			if (stop) return;
			usageRecent(5)
				.then((u) => !stop && setU5(u))
				.catch(() => {});
			if (accountsOnly) return;
			usageRecent(24)
				.then((u) => !stop && setU24(u))
				.catch(() => {});
		};
		// Sync the account usage check's catalog first so the report covers
		// every registered account; load runs regardless of sync failure.
		const catalog = accountsOnly ? Promise.resolve() : accountUsageProfilesSync(accountUsageProfiles(accounts));
		void catalog.catch(() => {}).then(load);
		const run = async (provider: UsageRefreshProvider) => {
			setRefreshing(provider);
			setRefreshError(null);
			setShowedLast(null);
			try {
				const preparation = prepareUsageRefresh(provider, accounts);
				if (preparation) await preparation;
				if (stop) return;
				const next = await usageRefresh(provider);
				if (!stop) {
					setU5(next.fiveHours);
					setU24(next.twentyFourHours);
					// The backend that checks them could not reach the provider,
					// or had not finished: the same words as a refresh that failed.
					if (next.refresh?.outcome === "unreachable") setRefreshError(provider);
					if (next.refresh?.outcome === "showedLast") setShowedLast(provider);
				}
			} catch {
				if (!stop) setRefreshError(provider);
			} finally {
				if (!stop) setRefreshing(null);
			}
		};
		const refreshNow = (provider: UsageRefreshProvider) => {
			if (stop || running) return Promise.resolve();
			const started = run(provider).finally(() => {
				running = null;
			});
			running = started;
			return started;
		};
		const idle = async () => {
			while (running) await running;
		};
		refresh.current = refreshNow;
		// Readings shown while the check's schedule is behind, as after a
		// sleep, get the same check a refresh starts, one provider at a time
		// and after any refresh already running.
		checkWhenBehind.current = async (providers) => {
			for (const provider of providers) {
				await idle();
				if (stop || !(await accountReadingsBehind(provider))) continue;
				await idle();
				if (stop) return;
				await refreshNow(provider);
			}
		};
		// The collector is a Python script, which Claude Code can't start on
		// Windows by its path, so it isn't offered there.
		if (!accountsOnly && detectDesktopPlatform() !== "windows")
			claudeCollectorStatus()
				.then((s) => !stop && setCollector(s))
				.catch(() => {});
		const unsubscribeRefresh = subscribeProviderUsageRefresh((next) => {
			if (stop) return;
			setU5(next.fiveHours);
			setU24(next.twentyFourHours);
		});
		const timer = setMaintenanceLaneInterval(
			load,
			2 * 60 * 1000,
			"usage-refresh",
		);
		return () => {
			stop = true;
			unsubscribeRefresh();
			clearMaintenanceLaneInterval(timer);
		};
	}, [accounts, accountsOnly]);

	return {
		u5,
		u24,
		collector,
		setCollector,
		refreshing,
		refreshError,
		showedLast,
		refresh: (provider: UsageRefreshProvider) => refresh.current(provider),
		checkWhenBehind: (providers: readonly UsageRefreshProvider[]) =>
			checkWhenBehind.current(providers),
	};
}

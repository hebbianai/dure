import { useCallback, useEffect, useMemo, useReducer, useRef, useState } from "react";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import {
	refreshBackendLogins,
	useBackendLoginSnapshotsForProviders,
} from "@/lib/agents/backendLoginRegistry";
import { accountProviders, signInKeepsWorkingLogin } from "@/lib/agents/providers";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { onLocalBackendUp } from "@/lib/platform/previousBackend";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import {
	collectExpiringSignIns,
	nextSignInExpiryTriggerMs,
	readSeenSignInExpiries,
	recordSeenSignInExpiries,
	type SeenSignInExpiries,
	type SignInExpiryNoticeBundle,
	type SignInExpirySource,
	selectSignInExpiryNotice,
	writeSeenSignInExpiries,
} from "@/lib/usage/signInExpiryNotice";
import { useStore } from "@/store";
import type { Provider } from "@/types";

const FOCUS_REFRESH_STALE_MS = 60 * 60 * 1000;
const EXPIRY_PROVIDERS: readonly Provider[] = accountProviders().filter(signInKeepsWorkingLogin);

export interface SignInExpiryNoticeState {
	readonly bundle: SignInExpiryNoticeBundle;
	signIn(): void;
	dismiss(): void;
}

/** Watches observed logins across this computer and connected servers in the
 * main window, surfacing one bundled notice 3 days ahead naming every login
 * ending in the next week together. */
export function useSignInExpiryNotice(enabled: boolean): SignInExpiryNoticeState | null {
	const accounts = useStore((state) => state.accounts);
	const agents = useStore((state) => state.agents);
	const sshHosts = useStore((state) => state.sshHosts);
	const snapshots = useBackendLoginSnapshotsForProviders(EXPIRY_PROVIDERS);
	const [seen, setSeen] = useState<SeenSignInExpiries>(() =>
		enabled ? readSeenSignInExpiries() : {},
	);
	const [tick, bumpTick] = useReducer((value: number) => value + 1, 0);
	const lastRefreshAt = useRef(0);

	const pairs = useMemo(() => {
		const seenPairs = new Map<string, { readonly profileId: string; readonly provider: Provider }>();
		const providerSet = new Set<Provider>(EXPIRY_PROVIDERS);
		const add = (profileId: string, provider: Provider) => {
			if (!providerSet.has(provider)) return;
			seenPairs.set(`${profileId}\u0000${provider}`, { profileId, provider });
		};
		for (const account of accounts) add(LOCAL_BACKEND_PROFILE, account.provider);
		for (const agent of agents) add(agentBackendProfileId(agent), agent.provider);
		for (const item of snapshots) add(item.profileId, item.provider);
		return [...seenPairs.values()].sort(
			(a, b) => a.profileId.localeCompare(b.profileId) || a.provider.localeCompare(b.provider),
		);
	}, [accounts, agents, snapshots]);
	const pairSignature = pairs.map((pair) => `${pair.profileId}\u0000${pair.provider}`).join("\n");

	useEffect(() => {
		if (!enabled || pairs.length === 0) return;
		const refreshAll = () => {
			lastRefreshAt.current = Date.now();
			for (const pair of pairs) {
				void refreshBackendLogins(pair.profileId, pair.provider).catch(() => {});
			}
		};
		refreshAll();
		const stopUp = onLocalBackendUp(() => {
			for (const pair of pairs) {
				if (pair.profileId === LOCAL_BACKEND_PROFILE) {
					void refreshBackendLogins(pair.profileId, pair.provider).catch(() => {});
				}
			}
		});
		const onReturn = () => {
			if (document.visibilityState === "hidden") return;
			bumpTick();
			if (Date.now() - lastRefreshAt.current >= FOCUS_REFRESH_STALE_MS) {
				refreshAll();
			}
		};
		window.addEventListener("focus", onReturn);
		document.addEventListener("visibilitychange", onReturn);
		return () => {
			stopUp();
			window.removeEventListener("focus", onReturn);
			document.removeEventListener("visibilitychange", onReturn);
		};
	}, [enabled, pairSignature]);

	const nowMs = Date.now();
	const entries = useMemo(() => {
		if (!enabled || snapshots.length === 0) return [];
		const serverNameByProfile = new Map<string, string>();
		for (const host of sshHosts) {
			serverNameByProfile.set(`ssh:${host.id}`, host.name);
		}
		const sources: SignInExpirySource[] = snapshots.map(({ profileId, provider, snapshot }) => ({
			backendProfileId: profileId,
			serverName:
				profileId === LOCAL_BACKEND_PROFILE
					? undefined
					: serverNameByProfile.get(profileId) ?? snapshot.routeAuthority.profileId,
			provider,
			snapshot,
			localAccounts: profileId === LOCAL_BACKEND_PROFILE ? accounts : undefined,
		}));
		return collectExpiringSignIns(sources, nowMs);
	}, [enabled, snapshots, sshHosts, accounts, tick]);

	const bundle = useMemo(
		() => (enabled ? selectSignInExpiryNotice(entries, seen, nowMs) : null),
		[enabled, entries, seen, nowMs],
	);

	// Wake once when an unseen 4–7 day login crosses into the 3-day trigger window.
	const nextTrigger = useMemo(
		() => (enabled && !bundle ? nextSignInExpiryTriggerMs(entries, seen, nowMs) : null),
		[enabled, bundle, entries, seen, nowMs],
	);
	useEffect(() => {
		if (nextTrigger === null) return;
		const delay = Math.min(Math.max(0, nextTrigger - Date.now()), 24 * 60 * 60 * 1000);
		const timer = window.setTimeout(bumpTick, delay);
		return () => window.clearTimeout(timer);
	}, [nextTrigger]);

	const acknowledge = useCallback(
		(items: SignInExpiryNoticeBundle["entries"]) => {
			setSeen((previous) => {
				const next = recordSeenSignInExpiries(previous, items, Date.now());
				writeSeenSignInExpiries(next);
				return next;
			});
		},
		[],
	);

	return useMemo(() => {
		if (!bundle) return null;
		return {
			bundle,
			signIn() {
				acknowledge(bundle.entries);
				openSettingsPage("accounts", {
					server: bundle.primary.backendProfileId,
					provider: bundle.primary.provider,
				});
			},
			dismiss() {
				acknowledge(bundle.entries);
			},
		};
	}, [bundle, acknowledge]);
}

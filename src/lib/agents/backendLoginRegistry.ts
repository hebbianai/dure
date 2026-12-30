import { useCallback, useEffect, useMemo } from "react";
import { create } from "zustand";
import { useShallow } from "zustand/react/shallow";
import {
	createAccountRecoveryClient,
	type RecoverySettingsSnapshot,
} from "@/lib/ipc/dureAccountRecovery";
import { type DureBackendRouteAuthorityV1, sameDureBackendRouteAuthority } from "@/lib/ipc/dureBackendRoute";
import { useReadAtBackendStart } from "@/lib/platform/previousBackend";
import type { Provider } from "@/types";

/**
 * What this window last read of one backend's registered logins for one
 * provider (`provider_recovery.get`): one entry per backend profile, provider
 * and exact route, shared by every surface that offers those logins (an
 * Agent's pane, its large window, the Work view, a shared conversation), so
 * none offers a login another refuses (#1432). A menu that opens reads it
 * again; with `observe`, the backend observes each login on its host as it
 * answers, which asks the provider about every one.
 */
export type BackendLoginRegistry = Pick<
	RecoverySettingsSnapshot,
	"profiles" | "policy" | "logins" | "names"
> &
	Partial<
		Pick<
			RecoverySettingsSnapshot,
			| "agentRan"
			| "blockedProfiles"
			| "defaultProviderIdentity"
			| "goOnWith"
			| "terminalsGoOnWith"
		>
	>;

interface Entry {
	readonly readAtMs?: number;
	readonly authority?: DureBackendRouteAuthorityV1;
	readonly registry?: RecoverySettingsSnapshot;
	readonly loading: boolean;
	readonly failed: boolean;
	/** The read out now asks the backend to observe its logins. */
	readonly observing: boolean;
}

const useEntries = create<Record<string, Entry>>(() => ({}));

/** The read each entry is waiting for; an older one answering later is
 * dropped. One read per entry and kind is out at a time. */
const latest = new Map<string, number>();
const inFlight = new Map<string, Promise<void>>();
let reads = 0;

interface Place {
	profileId: string;
	provider: Provider;
	/** The exact route to read on; the profile's selected route without. */
	routeAuthority?: DureBackendRouteAuthorityV1;
}

function entryKey({ profileId, provider, routeAuthority }: Place): string {
	const route = routeAuthority
		? `${routeAuthority.backend.id}:${routeAuthority.backend.generation}`
		: "";
	return `${profileId}\u0000${provider}\u0000${route}`;
}

/** The picker's last read, for naming a start without holding up its receipt. */
export function knownBackendLogins(profileId: string, provider: Provider) {
	return useEntries.getState()[entryKey({ profileId, provider })]?.registry;
}

/** Subscribes to whatever snapshot this window already holds for one backend
 * and provider without starting a read or observation scan. Selects the stored
 * Entry reference directly so Zustand 5 snapshots stay referentially stable. */
export function useKnownBackendLogins(
	profileId: string | undefined,
	provider: Provider | undefined,
): { readonly registry: BackendLoginRegistry; readonly readAtMs?: number } | undefined {
	const key = profileId && provider ? entryKey({ profileId, provider }) : undefined;
	const entry = useEntries((entries) => (key ? entries[key] : undefined));
	return entry?.registry ? (entry as { readonly registry: BackendLoginRegistry; readonly readAtMs?: number }) : undefined;
}

/** A failed start needs a fresh observation on its exact route. A failed
 * refresh leaves the old picker data available, but cannot clear the row. */
export async function observeBackendLogins(
	authority: DureBackendRouteAuthorityV1,
	provider: Provider,
	sinceMs: number,
) {
	const place = { profileId: authority.profileId, provider, routeAuthority: authority };
	await readBackendLogins(place, true);
	const entry = useEntries.getState()[entryKey(place)];
	if (!entry?.authority || entry.failed || entry.loading || entry.readAtMs === undefined ||
		entry.readAtMs <= sinceMs || !sameDureBackendRouteAuthority(entry.authority, authority)) return;
	return entry.registry;
}

const EMPTY: Entry = { loading: false, failed: false, observing: false };

function patch(key: string, next: Partial<Entry>) {
	useEntries.setState((entries) => ({
		[key]: { ...(entries[key] ?? EMPTY), ...next },
	}));
}

/** Publish a successful edit only to the registry it was made against. */
export function publishRecoverySettings(provider: Provider, snapshot: RecoverySettingsSnapshot, next: RecoverySettingsSnapshot) {
	const key = entryKey({ profileId: snapshot.routeAuthority.profileId, provider });
	if (useEntries.getState()[key]?.registry === snapshot) patch(key, { registry: next });
}

/** Reads one backend's logins into its entry; a read already out for the
 * same entry and kind is shared. */
function readBackendLogins(place: Place, observe: boolean): Promise<void> {
	const key = entryKey(place);
	const flight = `${key}\u0000${observe}`;
	const running = inFlight.get(flight);
	if (running) return running;
	const read = ++reads;
	const readAtMs = Date.now();
	latest.set(key, read);
	patch(key, { loading: true, failed: false, observing: observe });
	const done = createAccountRecoveryClient(place.profileId)
		.get(place.provider, place.routeAuthority, { observeLogins: observe })
		.then(
			(snapshot) => {
				if (latest.get(key) !== read) return;
				patch(key, {
					readAtMs,
					authority: snapshot.routeAuthority,
					registry: snapshot,
					loading: false,
					observing: false,
				});
			},
			() => {
				if (latest.get(key) !== read) return;
				patch(key, { loading: false, failed: true, observing: false });
			},
		)
		.finally(() => inFlight.delete(flight));
	inFlight.set(flight, done);
	return done;
}

/** Reads one backend's logins anew after they changed there: a read already
 * out may have been answered before the change. */
export async function refreshBackendLogins(
	profileId: string,
	provider: Provider,
): Promise<void> {
	const place = { profileId, provider };
	const active = inFlight.get(`${entryKey(place)}\u0000true`);
	if (active) await active;
	await readBackendLogins(place, true);
}

export interface BackendLogins {
	/** The latest registry read; undefined until the first read answers. */
	readonly registry?: BackendLoginRegistry;
	/** Nothing is read yet: the first read is out, or failed. Once read, the
	 * logins stay offered while a later read runs, and when it fails. */
	readonly loading: boolean;
	readonly failed: boolean;
	/** The backend is observing the logins already offered. */
	readonly observing: boolean;
	retry(): void;
}

/**
 * The registry of the backend `profileId` for `provider`, read once it is
 * named and again each time `open` turns on, observed when `observe`.
 * Nothing is read without a profile.
 */
export function useBackendLogins(
	profileId: string | undefined,
	provider: Provider,
	{
		routeAuthority,
		open,
		observe,
	}: {
		routeAuthority?: DureBackendRouteAuthorityV1;
		open: boolean;
		observe: boolean;
	},
): BackendLogins {
	const place = profileId ? { profileId, provider, routeAuthority } : undefined;
	const key = place && entryKey(place);
	const entry = useEntries((entries) => (key ? entries[key] : undefined));
	useEffect(() => {
		if (!place || !key) return;
		if (open || !useEntries.getState()[key]?.registry)
			void readBackendLogins(place, open && observe);
		// The route's identity is in `key`.
	}, [key, open, observe]);
	const retry = useCallback(() => {
		if (place) void readBackendLogins(place, open && observe);
	}, [key, open, observe]);
	const known = entry?.registry !== undefined;
	const failed = !known && (entry?.failed ?? false);
	const starting = useReadAtBackendStart(profileId, failed, retry);
	return {
		registry: entry?.registry,
		loading: !!key && !known && (starting || (entry?.loading ?? true)),
		failed: failed && !starting,
		observing: known && (entry?.observing ?? false),
		retry,
	};
}

/**
 * The same registry for a surface that only names logins (a list row, a
 * hover card; #3901): what the window last read, and one read of its own
 * where nothing has asked this backend for the provider yet. That read is
 * the one every reader shares and is never observed. A read that failed is
 * not asked again from here, so the name stays as it was, except once this
 * computer's backend is up that wasn't yet (#4418); a menu that opens asks
 * again. Nothing is read without a profile and a provider.
 */
export function useBackendLoginNames(
	profileId: string | undefined,
	provider: Provider | undefined,
): BackendLoginRegistry | undefined {
	const place = profileId && provider ? { profileId, provider } : undefined;
	const key = place && entryKey(place);
	const registry = useEntries((entries) =>
		key ? entries[key]?.registry : undefined,
	);
	const failed = useEntries((entries) => !!key && !entries[key]?.registry && entries[key]?.failed === true);
	useReadAtBackendStart(profileId, failed, () => {
		if (place) void readBackendLogins(place, false);
	});
	useEffect(() => {
		if (!place || !key) return;
		// An entry is there from the first read on, also while it is out and
		// after it failed.
		if (!useEntries.getState()[key]) void readBackendLogins(place, false);
		// The place is in `key`.
	}, [key]);
	return registry;
}

/**
 * The registries of several providers on the backend `profileId`, as a page
 * that lists all of them reads them, by provider: the same entries
 * `useBackendLogins` reads, each read again when `open` turns on. A provider
 * is absent until its first read answers.
 */
export function useBackendLoginRegistries(
	profileId: string,
	providers: readonly Provider[],
	{ open, observe }: { open: boolean; observe: boolean },
) {
	const keys = providers.map((provider) => entryKey({ profileId, provider }));
	const named = keys.join("\u0001");
	const entries = useEntries(useShallow((all) => keys.map((key) => all[key])));
	useEffect(() => {
		for (const provider of providers) {
			const place = { profileId, provider };
			if (open || !useEntries.getState()[entryKey(place)]?.registry)
				void readBackendLogins(place, open && observe);
		}
		// The providers are in `named`.
	}, [named, open, observe]);
	return useMemo(() => {
		const registries = new Map<Provider, RecoverySettingsSnapshot>();
		const failed = new Set<Provider>();
		const loading = new Set<Provider>();
		providers.forEach((provider, index) => {
			const entry = entries[index];
			if (entry?.registry) registries.set(provider, entry.registry);
			if (entry?.failed) failed.add(provider);
			if (!entry || entry.loading) loading.add(provider);
		});
		return { registries, failed, loading };
	}, [named, entries]);
}

/** Every backend snapshot this window currently holds for `providers` (selected
 * route per backend profile), so proactive notices read the single registry
 * owner instead of keeping a second copy. */
export function useBackendLoginSnapshotsForProviders(
	providers: readonly Provider[],
): ReadonlyArray<{
	readonly profileId: string;
	readonly provider: Provider;
	readonly snapshot: RecoverySettingsSnapshot;
}> {
	const entries = useEntries();
	const providerKey = providers.join("\u0001");
	return useMemo(() => {
		const wanted = new Set<string>(providers);
		const results: Array<{
			readonly profileId: string;
			readonly provider: Provider;
			readonly snapshot: RecoverySettingsSnapshot;
		}> = [];
		for (const [key, entry] of Object.entries(entries)) {
			if (!entry.registry) continue;
			const parts = key.split("\u0000");
			if (parts.length !== 3 || parts[2] !== "") continue;
			const [profileId, provider] = parts;
			if (!profileId || !wanted.has(provider)) continue;
			results.push({
				profileId,
				provider: provider as Provider,
				snapshot: entry.registry,
			});
		}
		return results;
	}, [entries, providerKey]);
}

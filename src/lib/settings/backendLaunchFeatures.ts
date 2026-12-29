import { useCallback, useEffect } from "react";
import { create } from "zustand";
import {
	type ExactResolvedPermission,
	resolvePlannedPermission,
} from "../../../cli/lib/contracts/permission-resolution.mjs";
import {
	launchFeatureChange,
	readBackendProviderLaunchDefaults,
	updateBackendProviderLaunchDefault,
} from "@/lib/settings/providerLaunchDefaults";
import type { ProviderLaunchDefaultsProjectionV1 } from "@/lib/settings/providerLaunchDefaultsContract";
import type { Provider } from "@/types";

/**
 * What this window last read of other backends' launch defaults
 * (`provider_launch_defaults.get`), one entry per backend profile; two of
 * one backend say the same. Each
 * backend owns its own (#2263): one that starts a Claude agent applies its
 * document, whichever computer asked. Settings → Backends and the New agent
 * dialog share these entries, so both say the same of a backend. This
 * computer's own launch defaults are the store's projection
 * (`providerLaunchDefaultsStoreSlice`).
 */
interface Entry {
	readonly projection?: ProviderLaunchDefaultsProjectionV1;
	readonly reading: boolean;
	readonly failed: boolean;
	/** Changes sent to the backend that have not answered yet. */
	readonly writes: number;
	/** The last failed change of each `provider/feature`, until another
	 * change of it starts: what it asked for, and why it failed. */
	readonly unwritten: Readonly<
		Record<string, { readonly enabled: boolean; readonly why: WriteRefusal }>
	>;
}

const EMPTY: Entry = {
	reading: false,
	failed: false,
	writes: 0,
	unwritten: {},
};

const useEntries = create<Record<string, Entry>>(() => ({}));

function patch(
	profileId: string,
	next: Partial<Entry> | ((entry: Entry) => Partial<Entry>),
) {
	useEntries.setState((entries) => {
		const entry = entries[profileId] ?? EMPTY;
		return {
			[profileId]: {
				...entry,
				...(typeof next === "function" ? next(entry) : next),
			},
		};
	});
}

/** Shows what `profileId`'s backend answered, `answered`, in its entry and
 * in that of every other profile of the same backend, as a server registered
 * as two Hosts has: it is one setting. What another holds wins when it is
 * newer, so a read that was out while a change was made through the other
 * brings nothing old back. Answers the profiles it showed it in. */
function show(
	profileId: string,
	answered: ProviderLaunchDefaultsProjectionV1,
): readonly string[] {
	const { id, generation } = answered.backend;
	const others = Object.entries(useEntries.getState()).filter(
		([other, { projection }]) =>
			other !== profileId &&
			projection?.backend.id === id &&
			projection.backend.generation === generation,
	);
	const newest = others.reduce(
		(best, [, { projection }]) =>
			projection && projection.document.revision > best.document.revision
				? projection
				: best,
		answered,
	);
	const shown = [profileId, ...others.map(([other]) => other)];
	for (const each of shown) patch(each, { projection: newest });
	return shown;
}

/** The read each entry waits for: an older one answering later is dropped. */
const latest = new Map<string, number>();
const inFlight = new Map<string, Promise<void>>();
let reads = 0;

function read(profileId: string): Promise<void> {
	const running = inFlight.get(profileId);
	if (running) return running;
	const started = ++reads;
	latest.set(profileId, started);
	patch(profileId, { reading: true });
	const done = readBackendProviderLaunchDefaults(profileId)
		.then(
			(projection) => {
				if (latest.get(profileId) !== started) return;
				patch(profileId, { reading: false, failed: false });
				show(profileId, projection);
			},
			() => {
				if (latest.get(profileId) === started)
					patch(profileId, { reading: false, failed: true });
			},
		)
		.finally(() => {
			if (inFlight.get(profileId) === done) inFlight.delete(profileId);
		});
	inFlight.set(profileId, done);
	return done;
}

/** A write's answer replaces what any read still out would say, so the next
 * read starts anew rather than join one whose answer is dropped. */
function project(
	profileId: string,
	projection: ProviderLaunchDefaultsProjectionV1,
) {
	for (const shown of show(profileId, projection)) {
		latest.set(shown, ++reads);
		inFlight.delete(shown);
		patch(shown, { reading: false, failed: false });
	}
}

const pair = (provider: Provider, feature: string) => `${provider}/${feature}`;

async function write(
	profileId: string,
	provider: Provider,
	feature: string,
	enabled: boolean,
): Promise<void> {
	const key = pair(provider, feature);
	patch(profileId, ({ writes, unwritten }) => ({
		writes: writes + 1,
		unwritten: Object.fromEntries(
			Object.entries(unwritten).filter(([name]) => name !== key),
		),
	}));
	try {
		await updateBackendProviderLaunchDefault(
			profileId,
			provider,
			launchFeatureChange(feature, enabled),
			{
				expectedBackend: useEntries.getState()[profileId]?.projection?.backend,
				project: (projection) => project(profileId, projection),
			},
		);
	} catch (error) {
		// A lost answer may hide a change: show what the backend holds.
		await read(profileId).catch(() => undefined);
		patch(profileId, ({ unwritten }) => ({
			unwritten: { ...unwritten, [key]: { enabled, why: writeRefusal(error) } },
		}));
	} finally {
		patch(profileId, ({ writes }) => ({ writes: writes - 1 }));
	}
}

/** Why a backend didn't take a change, in the words a person can act on. */
export type WriteRefusal =
	| "unreachable"
	| "changed"
	| "conflict"
	| "unsupported"
	| "other";

const REFUSALS: Readonly<Record<string, WriteRefusal>> = {
	provider_launch_defaults_transport_failed: "unreachable",
	provider_launch_defaults_unavailable: "unreachable",
	provider_launch_defaults_backend_changed: "changed",
	backend_transport_authority_changed: "changed",
	provider_launch_defaults_revision_conflict: "conflict",
	provider_launch_features_unsupported: "unsupported",
	provider_launch_defaults_feature_unsupported: "unsupported",
	backend_transport_capability_missing: "unsupported",
};

export function writeRefusal(error: unknown): WriteRefusal {
	const code = (error as { code?: unknown } | null)?.code;
	if (typeof code !== "string") return "other";
	return (
		REFUSALS[code] ??
		(code.startsWith("backend_transport_") ? "unreachable" : "other")
	);
}

/** Where one launch feature stands on a backend. */
export type BackendLaunchFeatureState =
	/** Nothing is read yet. */
	| "reading"
	/** The read failed and none succeeded before. */
	| "unreadable"
	/** The backend predates launch features. */
	| "unsupported"
	| "on"
	| "off";

export function backendLaunchFeatureState(
	entry: Pick<Entry, "projection" | "failed"> | undefined,
	provider: Provider,
	feature: string,
): BackendLaunchFeatureState {
	const projection = entry?.projection;
	if (!projection) return entry?.failed ? "unreadable" : "reading";
	if (projection.readerVersion < 2) return "unsupported";
	return projection.document.defaults[provider]?.features?.includes(feature)
		? "on"
		: "off";
}

export interface BackendLaunchFeature {
	readonly state: BackendLaunchFeatureState;
	/** A change sent to this backend is out, from here or another view. */
	readonly writing: boolean;
	/** Why the last change of this feature failed, while the backend holds
	 * something else than it asked for. */
	readonly writeFailure?: WriteRefusal;
	set(enabled: boolean): Promise<void>;
	retry(): void;
}

export function useBackendLaunchDefaults(profileId: string | undefined) {
	const entry = useEntries((entries) =>
		profileId ? entries[profileId] : undefined,
	);
	useEffect(() => {
		if (profileId) void read(profileId);
	}, [profileId]);
	return entry;
}

/**
 * One launch feature of `provider` on the backend `profileId` reaches, read
 * when the profile is named and changed there with `set`. Nothing is read
 * without a profile.
 */
export function useBackendLaunchFeature(
	profileId: string | undefined,
	provider: Provider,
	feature: string,
): BackendLaunchFeature {
	const entry = useBackendLaunchDefaults(profileId);
	const set = useCallback(
		async (enabled: boolean) => {
			if (profileId) await write(profileId, provider, feature, enabled);
		},
		[profileId, provider, feature],
	);
	const retry = useCallback(() => {
		if (profileId) void read(profileId);
	}, [profileId]);
	const state = profileId
		? backendLaunchFeatureState(entry, provider, feature)
		: "reading";
	const asked = entry?.unwritten[pair(provider, feature)];
	return {
		state,
		writing: (entry?.writes ?? 0) > 0,
		writeFailure:
			asked && state !== (asked.enabled ? "on" : "off") ? asked.why : undefined,
		set,
		retry,
	};
}

/** What the New agent dialog says of a launch feature for an agent that a
 * Host's backend starts, by that backend's setting (`there`) and this
 * computer's (`here`): nothing, when neither turns it on or nothing is read
 * yet. `off` offers to turn it on there. */
export type HostLaunchFeatureLine = "on" | "off" | "unsupported" | "unknown";

export function hostLaunchFeatureLine(
	here: boolean,
	there: BackendLaunchFeatureState,
): HostLaunchFeatureLine | null {
	if (there === "on") return "on";
	if (!here) return null;
	switch (there) {
		case "off":
			return "off";
		case "unsupported":
			return "unsupported";
		case "unreadable":
			return "unknown";
		default:
			return null;
	}
}

/** Where a provider's inherited launch permission stands on another backend. */
export type BackendLaunchPermissionState =
	| { readonly status: "reading" }
	| { readonly status: "unreadable" }
	| {
			readonly status: "ready";
			readonly resolved: ExactResolvedPermission;
	  };

export function backendLaunchPermissionState(
	entry: Pick<Entry, "projection" | "failed"> | undefined,
	provider: Provider,
): BackendLaunchPermissionState {
	const projection = entry?.projection;
	if (!projection) {
		return entry?.failed ? { status: "unreadable" } : { status: "reading" };
	}
	const resolved = resolvePlannedPermission({
		providerId: provider,
		permissionOverride: "inherit",
		defaultsDocument: projection.document,
	});
	return resolved ? { status: "ready", resolved } : { status: "unreadable" };
}

export interface BackendLaunchPermission {
	readonly state: BackendLaunchPermissionState;
	retry(): void;
}

/**
 * Effective inherited approval mode and origin for `provider` on the remote
 * backend `profileId` reaches. Shares the per-backend launch-defaults cache
 * with `useBackendLaunchFeature`; reads nothing without a profile.
 */
export function useBackendLaunchPermission(
	profileId: string | undefined,
	provider: Provider,
): BackendLaunchPermission {
	const entry = useBackendLaunchDefaults(profileId);
	const retry = useCallback(() => {
		if (profileId) void read(profileId);
	}, [profileId]);
	return {
		state: profileId
			? backendLaunchPermissionState(entry, provider)
			: { status: "reading" },
		retry,
	};
}

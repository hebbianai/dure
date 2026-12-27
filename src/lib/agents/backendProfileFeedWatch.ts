// Keeps one backend feed subscription per backend profile this window needs,
// and tells the feed's owner the moment a profile's subscription ends, so
// nothing it said is trusted past that.
//
// A healthy subscription costs no timers or reads here: the backend pushes
// changes. Only a failed or refused subscription is retried, with backoff.

import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { onLocalBackendUp } from "@/lib/platform/previousBackend";
import { useStore } from "@/store";

type StoreState = ReturnType<typeof useStore.getState>;

const RETRY_BASE_MS = 1_000;
const RETRY_MAX_MS = 5 * 60_000;
/** How long a subscription must stay open before its failures are forgiven:
 * a link that drops right after each open keeps backing off. */
export const BACKEND_FEED_STABLE_MS = 30_000;

interface BackendFeedSubscription {
	close(): Promise<void>;
}

/** Opens one profile's feed; `null` when its backend predates the feed. */
export type SubscribeBackendFeed<Event> = (
	profileId: string,
	onEvent: (event: Event) => void,
) => Promise<BackendFeedSubscription | null>;

type FeedFailure = { kind: "error" };

/** One feed, watched on every backend profile that `profiles` names. */
export interface BackendProfileFeed<Event extends { kind: string }> {
	/** The backend profiles this window needs the feed of. */
	profiles(state: StoreState): ReadonlySet<string>;
	/** Profiles supplied outside the agent and project stores. */
	onProfilesChanged?(reconcile: () => void): () => void;
	subscribe: SubscribeBackendFeed<Event>;
	/** One event from a live subscription of `profileId`. */
	apply(profileId: string, event: Exclude<Event, FeedFailure>): void;
	/** The profile's subscription opened. */
	opened?(profileId: string): void;
	/** The profile's subscription ended, failed or is no longer needed. */
	withdraw(profileId: string): void;
}

export function backendFeedRetryDelayMs(failures: number): number {
	return Math.min(RETRY_BASE_MS * 2 ** Math.min(failures, 16), RETRY_MAX_MS);
}

function watchProfile<Event extends { kind: string }>(
	profileId: string,
	feed: BackendProfileFeed<Event>,
): () => void {
	let stopped = false;
	let failures = 0;
	let attempt = 0;
	let retryTimer: ReturnType<typeof setTimeout> | undefined;
	let stableTimer: ReturnType<typeof setTimeout> | undefined;
	let subscription: BackendFeedSubscription | undefined;
	const release = () => {
		clearTimeout(stableTimer);
		stableTimer = undefined;
		const closing = subscription;
		subscription = undefined;
		void closing?.close().catch(() => {});
	};
	const retry = () => {
		if (stopped || retryTimer !== undefined) return;
		const delay = backendFeedRetryDelayMs(failures);
		failures += 1;
		retryTimer = setTimeout(() => {
			retryTimer = undefined;
			void open();
		}, delay);
	};
	// Ends the current attempt: nothing it delivers later applies.
	const fail = () => {
		attempt += 1;
		feed.withdraw(profileId);
		release();
		retry();
	};
	const open = async () => {
		if (stopped) return;
		const current = ++attempt;
		const isCurrent = () => !stopped && current === attempt;
		const onEvent = (event: Event) => {
			if (!isCurrent()) return;
			if (event.kind === "error") {
				fail();
				return;
			}
			feed.apply(profileId, event as Exclude<Event, FeedFailure>);
		};
		try {
			const opened = await feed.subscribe(profileId, onEvent);
			if (!isCurrent()) {
				void opened?.close().catch(() => {});
				return;
			}
			// The backend predates the feed: ask again later, in case it
			// is upgraded.
			if (opened === null) {
				fail();
				return;
			}
			subscription = opened;
			stableTimer = setTimeout(() => {
				stableTimer = undefined;
				if (isCurrent()) failures = 0;
			}, BACKEND_FEED_STABLE_MS);
			feed.opened?.(profileId);
		} catch {
			if (isCurrent()) fail();
		}
	};
	// A feed that waits for its next try because this computer's backend was
	// still starting opens as soon as that is up (#4418).
	const stopUps =
		profileId === LOCAL_BACKEND_PROFILE
			? onLocalBackendUp(() => {
					if (retryTimer === undefined) return;
					clearTimeout(retryTimer);
					retryTimer = undefined;
					failures = 0;
					void open();
				})
			: undefined;
	void open();
	return () => {
		if (stopped) return;
		stopped = true;
		stopUps?.();
		if (retryTimer !== undefined) clearTimeout(retryTimer);
		retryTimer = undefined;
		release();
		feed.withdraw(profileId);
	};
}

export function installBackendProfileFeedWatch<Event extends { kind: string }>(
	feed: BackendProfileFeed<Event>,
): () => void {
	const active = new Map<string, () => void>();
	let disposed = false;
	const reconcile = () => {
		if (disposed) return;
		const wanted = feed.profiles(useStore.getState());
		for (const [profileId, stop] of active) {
			if (wanted.has(profileId)) continue;
			stop();
			active.delete(profileId);
		}
		for (const profileId of wanted) {
			if (!active.has(profileId)) {
				active.set(profileId, watchProfile(profileId, feed));
			}
		}
	};
	const unsubscribe = useStore.subscribe((state, previous) => {
		if (
			state.agents !== previous.agents ||
			state.projects !== previous.projects
		)
			reconcile();
	});
	const stopProfiles = feed.onProfilesChanged?.(reconcile);
	reconcile();
	return () => {
		if (disposed) return;
		disposed = true;
		unsubscribe();
		stopProfiles?.();
		for (const stop of active.values()) stop();
		active.clear();
	};
}

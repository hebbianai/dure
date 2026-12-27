// What "This computer" says in Settings → Backends while an older Dure backend
// keeps this app's own from taking over (#1995).

import { useEffect, useRef } from "react";
import { create } from "zustand";
import {
	type BackendStart,
	followPreviousBackend,
	type PreviousBackend,
	type PreviousBackendEnd,
	type ShownPreviousBackend,
} from "@/lib/ipc/durePreviousBackend";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";

export const NO_PREVIOUS_BACKEND: ShownPreviousBackend = Object.freeze({
	appVersion: "",
	backend: null,
	end: null,
	underWay: false,
	startingCurrent: false,
	updatingData: false,
	start: null,
});

export const usePreviousBackendStore = create<{
	readonly shown: ShownPreviousBackend;
}>(() => ({ shown: NO_PREVIOUS_BACKEND }));

/** Keeps the store on what the native app shows every full window. */
export function startPreviousBackendWatch(): () => void {
	return followPreviousBackend((shown) =>
		usePreviousBackendStore.setState({ shown }),
	);
}

const startOf = (profileId: string | undefined, shown: ShownPreviousBackend) =>
	profileId === LOCAL_BACKEND_PROFILE ? shown.start : null;

/** Whether this computer's backend is known to be not there yet. */
const isAwaited = ({ start, updatingData }: ShownPreviousBackend) =>
	start === "starting" || start === "failed" || updatingData;

/** Whether a read of `profileId`'s backend can only fail for now: it is this
 * computer's, and it isn't there yet. */
export const isLocalBackendAwaited = (profileId: string): boolean =>
	profileId === LOCAL_BACKEND_PROFILE &&
	isAwaited(usePreviousBackendStore.getState().shown);

/** Calls `onUp` each time this computer's backend came up after a start or an
 * upgrade of its store that this window saw: what couldn't be read of it is
 * read again then (#4418). */
export function onLocalBackendUp(onUp: () => void): () => void {
	return usePreviousBackendStore.subscribe(({ shown }, { shown: before }) => {
		if (isAwaited(before) && !isAwaited(shown)) onUp();
	});
}

/** How the start of `profileId`'s backend goes, when it is this computer's and
 * this window hears of it. */
export function useBackendStart(profileId: string | undefined): BackendStart | null {
	return usePreviousBackendStore(({ shown }) => startOf(profileId, shown));
}

/** Whether the backend of `profileId` is this computer's and still starting:
 * nothing that waits for it has failed yet (#4418). Always false for a server,
 * which has a state of its own, and in a window nothing tells of the start. */
export function useBackendStarting(profileId: string | undefined): boolean {
	return useBackendStart(profileId) === "starting";
}

/** Whether this window hears how the start of `profileId`'s backend goes. */
export function useBackendStartTold(profileId: string | undefined): boolean {
	return useBackendStart(profileId) !== null;
}

/** The one rule for a view that reads the backend of `profileId` as the app
 * starts (#4418): while this answers true, a read that `failed` is not shown
 * as failed, and what was known stays; once the backend is up, `readAgain`
 * reads what failed until then, also after a start that had failed. */
export function useReadAtBackendStart(
	profileId: string | undefined,
	failed: boolean,
	readAgain: () => void,
): boolean {
	const latest = useRef({ failed, readAgain });
	latest.current = { failed, readAgain };
	const local = profileId === LOCAL_BACKEND_PROFILE;
	useEffect(
		() =>
			local
				? onLocalBackendUp(() => {
						if (latest.current.failed) latest.current.readAgain();
					})
				: undefined,
		[local],
	);
	return useBackendStarting(profileId);
}

/** The older backend has ended; what is left is this app's own to start. */
const GONE: ReadonlySet<PreviousBackendEnd> = new Set([
	"starting",
	"notStarted",
]);

/** Whether the older backend keeps this app's own from taking over. One that
 * answers doesn't: it serves until the new one, which hasn't started, can. */
export function previousBackendInTheWay({
	backend,
	end,
	underWay,
}: ShownPreviousBackend): boolean {
	return (
		backend !== null &&
		!(end && GONE.has(end)) &&
		(underWay || backend.state !== "answers")
	);
}

type PreviousBackendLine =
	| `end.${PreviousBackendEnd}`
	| `state.${PreviousBackend["state"]}`
	| "state.beingEnded"
	| "updatingData";

/** Said of one that can still be ended. Of anything else in the way, what it
 * is says more than that nothing was ended. */
const ENDED_NOTHING: ReadonlySet<PreviousBackendEnd> = new Set([
	"changed",
	"backendStarting",
	"failed",
]);

interface PreviousBackendView {
	/** What the row says: how the end goes, else what stands in the way. */
	readonly line: PreviousBackendLine;
	/** The check that failed, for `state.unverified`; null when it changed
	 * while it was read. */
	readonly failedCheck: PreviousBackend["checks"][number]["check"] | null;
	/** The process an end is offered for; null offers none. */
	readonly endable: string | null;
	/** Whether what is known of the process can still be looked at. */
	readonly details: boolean;
}

/** What the row shows, or null while nothing is in the way or updating. */
export function previousBackendView({
	backend,
	end,
	underWay,
	updatingData,
}: ShownPreviousBackend): PreviousBackendView | null {
	const gone = end !== null && GONE.has(end);
	if (updatingData && (!backend || gone)) {
		return {
			line: "updatingData",
			failedCheck: null,
			endable: null,
			details: false,
		};
	}
	if (!backend) return null;
	const saysEnd =
		end !== null && (backend.state === "hung" || !ENDED_NOTHING.has(end));
	return {
		line: saysEnd
			? `end.${end}`
			: `state.${backend.beingEnded ? "beingEnded" : backend.state}`,
		failedCheck: backend.checks.find(({ ok }) => !ok)?.check ?? null,
		// One that was told to stop and still runs takes no second try: only
		// what it holds, or a restart, settles that.
		endable:
			underWay || gone || end === "stillRunning" || backend.state !== "hung"
				? null
				: backend.process,
		details: !underWay && !gone,
	};
}

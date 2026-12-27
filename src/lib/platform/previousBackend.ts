// What "This computer" says in Settings → Backends while an older Dure backend
// keeps this app's own from taking over (#1995).

import { create } from "zustand";
import {
	followPreviousBackend,
	type PreviousBackend,
	type PreviousBackendEnd,
	type ShownPreviousBackend,
} from "@/lib/ipc/durePreviousBackend";

export const NO_PREVIOUS_BACKEND: ShownPreviousBackend = Object.freeze({
	appVersion: "",
	backend: null,
	end: null,
	underWay: false,
	startingCurrent: false,
	updatingData: false,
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

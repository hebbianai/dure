import { useCallback, useSyncExternalStore } from "react";

/** When each backend profile last answered a request from this window: the
 * moment a request through `createDureBackendRequester` came back with an
 * answer that passed the envelope check. Requests wait for the app's backend
 * start, so a start failure from before that moment is over (#1736). */
export class DureBackendAnswers {
	private readonly latest = new Map<string, number>();
	private readonly listeners = new Set<() => void>();

	note(profileId: string, atMs: number = Date.now()): void {
		if ((this.latest.get(profileId) ?? Number.NEGATIVE_INFINITY) >= atMs) {
			return;
		}
		this.latest.set(profileId, atMs);
		for (const listener of this.listeners) listener();
	}

	/** Whether `profileId`'s backend answered after `sinceMs`. */
	answeredSince(profileId: string, sinceMs: number): boolean {
		return (this.latest.get(profileId) ?? Number.NEGATIVE_INFINITY) > sinceMs;
	}

	subscribe = (listener: () => void): (() => void) => {
		this.listeners.add(listener);
		return () => {
			this.listeners.delete(listener);
		};
	};
}

export const dureBackendAnswers = new DureBackendAnswers();

const notWatching = () => () => {};

/** Whether `profileId`'s backend answered after `sinceMs`; nothing is
 * watched while there is no moment to compare with. It changes once, so a
 * view re-renders when the answer comes and not on every request. */
export function useDureBackendAnsweredSince(
	profileId: string,
	sinceMs: number | undefined,
	answers: DureBackendAnswers = dureBackendAnswers,
): boolean {
	return useSyncExternalStore(
		sinceMs === undefined ? notWatching : answers.subscribe,
		useCallback(
			() => sinceMs !== undefined && answers.answeredSince(profileId, sinceMs),
			[answers, profileId, sinceMs],
		),
	);
}

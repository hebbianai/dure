import { useCallback, useSyncExternalStore } from "react";
import {
	type HmuxPaneHealth,
	type HmuxPaneHealthObservation,
	observeHmuxPaneHealth,
	sameHmuxPaneHealth,
} from "@/lib/terminal/terminalHealth";

export interface HmuxPaneHealthPresentation {
	readonly state: HmuxPaneHealth["state"];
	readonly reason: HmuxPaneHealth["reason"];
	readonly terminalEpoch: HmuxPaneHealth["terminalEpoch"];
	readonly receivedSequence: HmuxPaneHealth["receivedSequence"];
	readonly presentedSequence: HmuxPaneHealth["presentedSequence"];
}

/** A recovery that replaces the pane's session from outside its attachment. */
interface HmuxPaneRecoveryRecord {
	/** Tells this recovery from the pane's next one. */
	readonly id: string;
	readonly health: HmuxPaneHealth & { readonly reason: string };
	/** The operation that still runs; absent once it failed. */
	readonly running?: HmuxPaneRecovery;
	/** The pane's view let go of the session it showed when this began. */
	readonly sessionReplaced?: boolean;
	/** The operation is over; only the pane's next session is awaited. */
	readonly awaitsSession?: boolean;
}

/** The two facts behind a pane's health, each with one writer: what its own
 * attachment observed, and a recovery that runs beside it. */
interface HmuxPaneHealthFacts {
	readonly attachment?: HmuxPaneHealth;
	readonly recovery?: HmuxPaneRecoveryRecord;
}

interface HmuxPaneHealthEntry extends HmuxPaneHealthFacts {
	readonly presentation: HmuxPaneHealthPresentation;
}

const paneHealth = new Map<string, HmuxPaneHealthEntry>();
const presentationListeners = new Map<string, Set<() => void>>();
const recoveryListeners = new Set<() => void>();

function projectPresentation(
	health: HmuxPaneHealth,
): HmuxPaneHealthPresentation {
	return {
		state: health.state,
		reason: health.reason,
		terminalEpoch: health.terminalEpoch,
		receivedSequence:
			health.state === "live" ? undefined : health.receivedSequence,
		presentedSequence:
			health.state === "live" ? undefined : health.presentedSequence,
	};
}

function effectiveHealth(
	facts: HmuxPaneHealthFacts | undefined,
): HmuxPaneHealth | undefined {
	return facts?.recovery?.health ?? facts?.attachment;
}

function runningRecovery(
	facts: HmuxPaneHealthFacts | undefined,
): HmuxPaneRecoveryRecord | undefined {
	return facts?.recovery?.running ? facts.recovery : undefined;
}

function notifyPresentation(paneHealthId: string): void {
	for (const listener of presentationListeners.get(paneHealthId) ?? []) {
		listener();
	}
}

function subscribePresentation(
	paneHealthId: string,
	listener: () => void,
): () => void {
	let listeners = presentationListeners.get(paneHealthId);
	if (!listeners) {
		listeners = new Set();
		presentationListeners.set(paneHealthId, listeners);
	}
	listeners.add(listener);
	return () => {
		listeners?.delete(listener);
		if (listeners?.size === 0) presentationListeners.delete(paneHealthId);
	};
}

export function getHmuxPaneHealth(
	paneHealthId: string,
): HmuxPaneHealth | undefined {
	return effectiveHealth(paneHealth.get(paneHealthId));
}

function getHmuxPaneHealthPresentation(
	paneHealthId: string,
): HmuxPaneHealthPresentation | undefined {
	return paneHealth.get(paneHealthId)?.presentation;
}

function commitHealth(paneHealthId: string, facts: HmuxPaneHealthFacts): void {
	const recoveryChanged =
		paneHealth.get(paneHealthId)?.recovery !== facts.recovery;
	commitPresentation(paneHealthId, facts);
	if (recoveryChanged) for (const listener of recoveryListeners) listener();
}

function commitPresentation(
	paneHealthId: string,
	facts: HmuxPaneHealthFacts,
): void {
	const health = effectiveHealth(facts);
	if (!health) {
		if (paneHealth.delete(paneHealthId)) notifyPresentation(paneHealthId);
		return;
	}
	const previous = paneHealth.get(paneHealthId)?.presentation;
	const next = projectPresentation(health);
	const unchanged = previous !== undefined && sameHmuxPaneHealth(previous, next);
	paneHealth.set(paneHealthId, {
		...facts,
		presentation: unchanged ? previous : next,
	});
	if (!unchanged) notifyPresentation(paneHealthId);
}

/** Reduce one exact observation of the pane's own attachment. A frame proves
 * the pane shows a session, so it ends any recovery's word on it; every other
 * observation waits behind a recovery that still runs. */
export function publishHmuxPaneHealthObservation(
	paneHealthId: string,
	observation: HmuxPaneHealthObservation,
	updatedAt = Date.now(),
): void {
	const previous = paneHealth.get(paneHealthId);
	const observed = observeHmuxPaneHealth(
		previous?.attachment,
		observation,
		updatedAt,
	);
	const attachment = sameHmuxPaneHealth(previous?.attachment, observed)
		? previous?.attachment
		: observed;
	const recovery =
		observation.kind === "connection" ? runningRecovery(previous) : undefined;
	if (
		attachment === previous?.attachment &&
		recovery === previous?.recovery
	) {
		return;
	}
	commitHealth(paneHealthId, { attachment, recovery });
}

/** One running recovery. Only `end` and `fail` finish it, and only the pane's
 * latest recovery is heard. */
export interface HmuxPaneRecovery {
	/** It gave up: the pane says so until its attachment says something newer
	 * or another recovery starts. */
	fail(reason: string): void;
	/** It is over, however it went: the pane shows its attachment's own health
	 * again, or none where no terminal is attached. */
	end(): void;
	/** It is over, but the pane may learn of its new session later: the pane
	 * goes on saying so until its view lets go of the lost session, for at
	 * most `waitMs`. */
	endWithNextSession(waitMs: number): void;
}

/** Show the pane as recovering while an operation outside its attachment
 * replaces its session. The caller owns the end: a pane without a terminal
 * has no frame that would end it. */
export function beginHmuxPaneRecovery(
	paneHealthId: string,
	reason: string,
): HmuxPaneRecovery {
	const id = crypto.randomUUID();
	/** Replaces this recovery's record while the pane still listens to it. */
	const update = (
		next: (
			record: HmuxPaneRecoveryRecord,
		) => HmuxPaneRecoveryRecord | undefined,
	) => {
		const current = paneHealth.get(paneHealthId);
		if (current?.recovery?.running !== recovery) return;
		commitHealth(paneHealthId, {
			attachment: current.attachment,
			recovery: next(current.recovery),
		});
	};
	const end = () => update(() => undefined);
	const recovery: HmuxPaneRecovery = {
		fail: (cause) =>
			update(() => ({
				id,
				health: { state: "error", reason: cause, updatedAt: Date.now() },
			})),
		end,
		endWithNextSession: (waitMs) => {
			update((record) =>
				record.sessionReplaced ? undefined : { ...record, awaitsSession: true },
			);
			globalThis.setTimeout(end, waitMs);
		},
	};
	commitHealth(paneHealthId, {
		attachment: paneHealth.get(paneHealthId)?.attachment,
		recovery: {
			id,
			health: { state: "recovering", reason, updatedAt: Date.now() },
			running: recovery,
		},
	});
	return recovery;
}

/** What this window's recoveries say about one pane. */
export interface HmuxPaneRecoveryReport {
	readonly paneHealthId: string;
	readonly recoveryId: string;
	/** What recovers the pane, or why that gave up once it no longer runs. */
	readonly reason: string;
	readonly running: boolean;
}

/** Every pane's latest recovery that still has a word on it. */
export function hmuxPaneRecoveryReports(): HmuxPaneRecoveryReport[] {
	return [...paneHealth].flatMap(([paneHealthId, { recovery }]) =>
		recovery
			? [
					{
						paneHealthId,
						recoveryId: recovery.id,
						reason: recovery.health.reason,
						running: recovery.running !== undefined,
					},
				]
			: [],
	);
}

/** Calls back whenever a recovery begins, gives up or ends. */
export function subscribeHmuxPaneRecoveries(listener: () => void): () => void {
	recoveryListeners.add(listener);
	return () => {
		recoveryListeners.delete(listener);
	};
}

/** Forget what the pane's view knew: what its attachment observed and how the
 * last recovery failed. A recovery that still runs is not the view's to end,
 * only one that awaits the session the view turns to. */
export function clearHmuxPaneHealth(paneHealthId: string): void {
	const running = runningRecovery(paneHealth.get(paneHealthId));
	commitHealth(paneHealthId, {
		recovery:
			running && !running.awaitsSession
				? { ...running, sessionReplaced: true }
				: undefined,
	});
}

export function useHmuxPaneHealthPresentation(
	paneHealthId: string,
): HmuxPaneHealthPresentation | undefined {
	const subscribe = useCallback(
		(listener: () => void) => subscribePresentation(paneHealthId, listener),
		[paneHealthId],
	);
	const getSnapshot = useCallback(
		() => getHmuxPaneHealthPresentation(paneHealthId),
		[paneHealthId],
	);
	return useSyncExternalStore(
		subscribe,
		getSnapshot,
		getSnapshot,
	);
}

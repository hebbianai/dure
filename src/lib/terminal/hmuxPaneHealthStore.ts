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
	/** Whose word this is: that of a recovery outside the pane's own view, which
	 * brings its session back right now or gave up; absent where the pane's
	 * attachment speaks, which reads `recovering` and `error` too. */
	readonly recovery?: "running" | "failed";
}

/** A recovery that replaces the pane's session from outside its attachment. */
interface HmuxPaneRecoveryRecord {
	readonly health: HmuxPaneHealth;
	/** The operation that still runs; absent once it failed. */
	readonly running?: HmuxPaneRecovery;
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

function projectPresentation(
	health: HmuxPaneHealth,
	recovery: HmuxPaneHealthPresentation["recovery"],
): HmuxPaneHealthPresentation {
	return {
		state: health.state,
		reason: health.reason,
		terminalEpoch: health.terminalEpoch,
		receivedSequence:
			health.state === "live" ? undefined : health.receivedSequence,
		presentedSequence:
			health.state === "live" ? undefined : health.presentedSequence,
		...(recovery && { recovery }),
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
	const health = effectiveHealth(facts);
	if (!health) {
		if (paneHealth.delete(paneHealthId)) notifyPresentation(paneHealthId);
		return;
	}
	const previous = paneHealth.get(paneHealthId)?.presentation;
	const next = projectPresentation(
		health,
		facts.recovery && (facts.recovery.running ? "running" : "failed"),
	);
	const unchanged =
		previous !== undefined &&
		previous.recovery === next.recovery &&
		sameHmuxPaneHealth(previous, next);
	paneHealth.set(paneHealthId, {
		...facts,
		presentation: unchanged ? previous : next,
	});
	if (!unchanged) notifyPresentation(paneHealthId);
}

/** Reduce one exact observation of the pane's own attachment. A frame proves
 * the pane shows a session, so it ends any recovery's word on it. Every other
 * observation waits behind a recovery that still runs, and an attachment that
 * only goes on retrying the lost session has nothing newer to say than a
 * recovery that gave up. */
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
	const retries =
		observation.kind === "connection" && observation.state === "recovering";
	const recovery = retries
		? previous?.recovery
		: observation.kind === "connection"
			? runningRecovery(previous)
			: undefined;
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
}

/** Show the pane as recovering while an operation outside its attachment
 * replaces its session. The caller owns the end: a pane without a terminal
 * has no frame that would end it. */
export function beginHmuxPaneRecovery(
	paneHealthId: string,
	reason: string,
): HmuxPaneRecovery {
	const settle = (health?: HmuxPaneHealth) => {
		const current = paneHealth.get(paneHealthId);
		if (current?.recovery?.running !== recovery) return;
		commitHealth(paneHealthId, {
			attachment: current.attachment,
			recovery: health && { health },
		});
	};
	const recovery: HmuxPaneRecovery = {
		fail: (cause) =>
			settle({ state: "error", reason: cause, updatedAt: Date.now() }),
		end: () => settle(),
	};
	commitHealth(paneHealthId, {
		attachment: paneHealth.get(paneHealthId)?.attachment,
		recovery: {
			health: { state: "recovering", reason, updatedAt: Date.now() },
			running: recovery,
		},
	});
	return recovery;
}

/** Forget what the pane's view knew: what its attachment observed and how the
 * last recovery failed. A recovery that still runs is not the view's to end. */
export function clearHmuxPaneHealth(paneHealthId: string): void {
	commitHealth(paneHealthId, {
		recovery: runningRecovery(paneHealth.get(paneHealthId)),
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

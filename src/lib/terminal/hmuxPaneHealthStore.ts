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
	/** Its word on the pane; absent once it brought the session back. */
	readonly health?: HmuxPaneHealth & { readonly reason: string };
	/** Who still has a say in it; absent once it is settled. */
	readonly running?: HmuxPaneRecovery;
	/** The pane's view turned to another session since this began. */
	readonly sessionReplaced?: boolean;
	/** It brought a session back that the pane's view has yet to turn to. */
	readonly awaitsSession?: boolean;
}

/** The two facts behind a pane's health, each with one writer: what its own
 * attachment observed, and a recovery that runs beside it. */
interface HmuxPaneHealthFacts {
	readonly attachment?: HmuxPaneHealth;
	readonly recovery?: HmuxPaneRecoveryRecord;
}

interface HmuxPaneHealthEntry extends HmuxPaneHealthFacts {
	readonly presentation?: HmuxPaneHealthPresentation;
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

/** The recovery as a newer word from the pane's own view or attachment leaves
 * it: a failure is superseded, the rest stands. */
function withoutFailure(
	facts: HmuxPaneHealthFacts | undefined,
): HmuxPaneRecoveryRecord | undefined {
	const recovery = facts?.recovery;
	return recovery?.running || !recovery?.health ? recovery : undefined;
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
		const presented = paneHealth.get(paneHealthId)?.presentation;
		if (facts.recovery) paneHealth.set(paneHealthId, facts);
		else paneHealth.delete(paneHealthId);
		if (presented) notifyPresentation(paneHealthId);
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
	const standing = withoutFailure(previous);
	const recovery =
		standing?.health && observation.kind !== "connection"
			? { id: standing.id }
			: standing;
	if (
		attachment === previous?.attachment &&
		recovery === previous?.recovery
	) {
		return;
	}
	commitHealth(paneHealthId, { attachment, recovery });
}

/** One recovery. It is settled once, and only the pane's latest recovery is
 * heard. */
export interface HmuxPaneRecovery {
	/** It gave up: the pane says so until its attachment says something newer
	 * or another recovery starts. */
	fail(reason: string): void;
	/** It brought the pane's session back: the pane shows its attachment's own
	 * health again, or none where no terminal is attached. */
	restored(): void;
	/** As `restored`, for a window that learns of the new session later: the
	 * pane goes on saying it recovers until its view turns to that session, for
	 * at most `waitMs`. */
	restoredElsewhere(waitMs: number): void;
	/** It is over and changed nothing, or nobody knows how it went. */
	end(): void;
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
	const restored = () => update(() => ({ id }));
	const recovery: HmuxPaneRecovery = {
		fail: (cause) =>
			update(() => ({
				id,
				health: { state: "error", reason: cause, updatedAt: Date.now() },
			})),
		restored,
		restoredElsewhere: (waitMs) => {
			const record = paneHealth.get(paneHealthId)?.recovery;
			if (record?.sessionReplaced) return restored();
			if (record?.awaitsSession) return;
			update((running) => ({ ...running, awaitsSession: true }));
			globalThis.setTimeout(restored, waitMs);
		},
		end: () => update(() => undefined),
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

/** How one pane's latest recovery stands. */
export type HmuxPaneRecoveryReport = {
	readonly paneHealthId: string;
	readonly recoveryId: string;
} & (
	| {
			readonly state: "running" | "failed";
			/** What recovers the pane, or why that gave up. */
			readonly reason: string;
	  }
	| { readonly state: "restored" }
);

/** Every pane's latest recovery, unless it changed nothing. */
export function hmuxPaneRecoveryReports(): HmuxPaneRecoveryReport[] {
	const reports: HmuxPaneRecoveryReport[] = [];
	for (const [paneHealthId, { recovery }] of paneHealth) {
		if (!recovery) continue;
		const { id: recoveryId, health, running } = recovery;
		reports.push({
			paneHealthId,
			recoveryId,
			...(health
				? { state: running ? "running" : "failed", reason: health.reason }
				: { state: "restored" }),
		});
	}
	return reports;
}

/** Calls back whenever how a recovery stands may have changed. */
export function subscribeHmuxPaneRecoveries(listener: () => void): () => void {
	recoveryListeners.add(listener);
	return () => {
		recoveryListeners.delete(listener);
	};
}

/** Forget what the pane's view knew: what its attachment observed and how the
 * last recovery failed. A recovery that still runs is not the view's to end. */
export function clearHmuxPaneHealth(paneHealthId: string): void {
	commitHealth(paneHealthId, {
		recovery: withoutFailure(paneHealth.get(paneHealthId)),
	});
}

/** The pane's view turned from one session to another: the one a recovery
 * brought back, if that is what the pane awaits. */
export function replaceHmuxPaneSession(paneHealthId: string): void {
	const facts = paneHealth.get(paneHealthId);
	const running = runningRecovery(facts);
	if (!running) return;
	commitHealth(paneHealthId, {
		attachment: facts?.attachment,
		recovery: running.awaitsSession
			? { id: running.id }
			: { ...running, sessionReplaced: true },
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

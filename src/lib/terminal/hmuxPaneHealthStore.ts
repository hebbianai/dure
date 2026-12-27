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
	/** Tells this recovery from the pane's next one. */
	readonly id: string;
	readonly health: HmuxPaneHealth & { readonly reason: string };
	/** The operation that still runs; absent once it failed. */
	readonly running?: HmuxPaneRecovery;
	/** It failed to make the session the pane attaches to. */
	readonly sessionNeverStarted?: boolean;
	/** The pane's view turned to another session since this began. */
	readonly sessionReplaced?: boolean;
	/** Another window runs it and has brought a session back, which the pane's
	 * view here has yet to turn to. */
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
/** The recovery that last brought each pane's session back, by pane. It has no
 * word on the pane here; a window that still waits for the session has. */
const restoringRecoveries = new Map<string, string>();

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
 * recovery that gave up. Nor has any word but a frame where that recovery
 * failed to start the session: the attachment then fails because of it. */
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
	const recovery = retries ||
		(observation.kind === "connection" &&
			previous?.recovery?.sessionNeverStarted)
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
	// Only a frame ends a recovery that still runs: the pane shows a session.
	const running = runningRecovery(previous);
	if (running && !recovery) restoringRecoveries.set(paneHealthId, running.id);
	commitHealth(paneHealthId, { attachment, recovery });
}

/** One recovery. It is settled once, and only the pane's latest recovery is
 * heard. */
export interface HmuxPaneRecovery {
	/** It gave up: the pane says so until its attachment says something newer
	 * or another recovery starts. Where it never started the session, only a
	 * frame is newer. */
	fail(reason: string, options?: { sessionNeverStarted: boolean }): void;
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
	const end = () => update(() => undefined);
	const recovery: HmuxPaneRecovery = {
		fail: (cause, options) =>
			update(() => ({
				id,
				health: { state: "error", reason: cause, updatedAt: Date.now() },
				...options,
			})),
		restored: () =>
			update(() => {
				restoringRecoveries.set(paneHealthId, id);
				return undefined;
			}),
		restoredElsewhere: (waitMs) => {
			const record = paneHealth.get(paneHealthId)?.recovery;
			if (record?.running !== recovery || record.awaitsSession) return;
			if (record.sessionReplaced) return end();
			update((running) => ({ ...running, awaitsSession: true }));
			globalThis.setTimeout(end, waitMs);
		},
		end,
	};
	restoringRecoveries.delete(paneHealthId);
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
		reports.push({
			paneHealthId,
			recoveryId: recovery.id,
			state: recovery.running ? "running" : "failed",
			reason: recovery.health.reason,
		});
	}
	for (const [paneHealthId, recoveryId] of restoringRecoveries) {
		reports.push({ paneHealthId, recoveryId, state: "restored" });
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
		recovery: runningRecovery(paneHealth.get(paneHealthId)),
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
			? undefined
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

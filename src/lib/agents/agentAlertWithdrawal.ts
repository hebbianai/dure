// Desktop alert withdrawal (#5689): remembers the agent alerts this window
// delivered and takes each back off the system's notification list once its
// matter is settled — its message or turn read on any device, or its request
// answered, resumed or replaced.
//
// Every settlement decision is a pure function over the authoritative state
// this window already holds (`useAgentAttention` and `directConversations`).
// Unknown, incomplete, or unreachable state never settles an alert.
import {
	type AttentionEpisodeKind,
	listedDisplayStates,
	useAgentAttention,
} from "@/lib/agents/agentAttentionStore";
import type { AgentReadMarks } from "@/lib/agents/agentReadMarks";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { systemWithdraw } from "@/lib/settings/notify";
import {
	directConversations,
	watchDirectConversations,
} from "@/lib/team/direct/appDirectConversations";

/** As many delivered alerts as `notification_withdrawal.rs` keeps. */
export const MAX_TRACKED_AGENT_ALERTS = 256;

/** The non-completion attention waits and exits an agent alert can be about. */
export type AgentWaitAlertKind = Exclude<AttentionEpisodeKind, "done"> | "exited";

/** One desktop alert tracked until its matter is settled. */
export type TrackedAgentAlert =
	| {
			readonly kind: "wait";
			readonly eventId: string;
			readonly agentId: string;
			readonly wait: AgentWaitAlertKind;
	  }
	| {
			readonly kind: "limit";
			readonly eventId: string;
			readonly agentId: string;
			/** Recovery already waits to resume this agent automatically. */
			readonly waiting: boolean;
	  }
	| {
			readonly kind: "answer";
			readonly eventId: string;
			readonly agentId: string;
			readonly terminalEpoch: string;
			readonly turns: number;
	  }
	| {
			readonly kind: "kept";
			readonly eventId: string;
			/** Backend profile IDs reaching the server that kept this message
			 *  (including SSH aliases to the same backend). */
			readonly profiles: ReadonlySet<string>;
			readonly organization: string;
			readonly conversation: string;
			readonly seq: number;
	  }
	| {
			readonly kind: "summary";
			readonly eventId: string;
			/** Backend profile IDs reaching the server that raised this summary. */
			readonly profiles: ReadonlySet<string>;
			readonly organization: string;
			readonly conversation: string;
			readonly seq: number;
	  };

/** Resolved display and episode facts used to judge wait and limit alerts. */
export interface WaitSettlementSnapshot {
	/** Resolved display state per agent (`listedDisplayStates`), or per free
	 *  terminal session. Absent or `"unknown"` proves nothing and keeps alerts. */
	readonly displayStates: Readonly<Record<string, AgentDisplayState | undefined>>;
	readonly episodeIds?: Readonly<Record<string, string | undefined>>;
	readonly episodeKinds?: Readonly<Record<string, AttentionEpisodeKind | undefined>>;
}

/** Per-profile monotonic counters of direct conversation backend `recent` reads. */
interface ProfileReadProgress {
	readonly started: number;
	readonly completed: number;
}

/** Personal-workspace direct conversation facts used to judge kept Work alerts. */
export interface DirectReadSnapshot {
	readonly rows: readonly {
		readonly profile: string;
		readonly organization?: string;
		readonly conversation: string;
		/** Highest loaded message sequence on this row, guarding against
		 *  `heardReadMark` advancing `lastReadSeq` ahead of an unfetched question. */
		readonly newestSeq: number;
		readonly lastReadSeq: number;
		readonly unread: number;
		readonly asking?: number;
	}[];
	/** Profiles whose direct conversation list is `"ready"` and complete (no
	 *  unfetched older page, so `rows` covers every conversation on that backend). */
	readonly completeProfiles: ReadonlySet<string>;
	/** Per-profile backend read progress (`started` before `ask()`, `completed`
	 *  once fresh rows land), guarding summaries against stale pre-summary rows. */
	readonly profileReads?: Readonly<Record<string, ProfileReadProgress | undefined>>;
}

/** Whether `displayState` is still the wait `wait` alerted about. */
export function isWaitStateActive(
	wait: AgentWaitAlertKind,
	displayState: AgentDisplayState,
): boolean {
	switch (wait) {
		case "approval":
			return displayState === "blocked";
		case "input":
			return displayState === "input";
		case "signIn":
			return displayState === "signedOut";
		case "failure":
			return displayState === "error" || displayState === "limit";
		case "exited":
			return displayState === "exited";
	}
}

/** Whether a wait or exit alert is settled by `snapshot`. Unknown state never
 *  settles an alert; `"exited"` never settles a `"failure"` alert on its own
 *  (a failed agent put to rest streams `"exited"` before async recovery facts
 *  flip its listed state back to `"error"` / `"limit"`). A newer non-completion
 *  wait episode replaces an older one on the same agent without touching an
 *  `"exited"` alert. */
export function isWaitAlertSettled(
	alert: Extract<TrackedAgentAlert, { kind: "wait" }>,
	snapshot: WaitSettlementSnapshot,
): boolean {
	const current = snapshot.displayStates[alert.agentId];
	if (current === undefined || current === "unknown") return false;
	if (alert.wait === "failure" && current === "exited") return false;
	if (!isWaitStateActive(alert.wait, current)) return true;
	const latestId = snapshot.episodeIds?.[alert.agentId];
	const latestKind = snapshot.episodeKinds?.[alert.agentId];
	return (
		alert.wait !== "exited" &&
		latestId !== undefined &&
		latestId !== alert.eventId &&
		latestKind !== undefined &&
		latestKind !== "done"
	);
}

/** Whether an agent's answer alert for `(terminalEpoch, turns)` has been read. */
export function isAnswerAlertSettled(
	alert: Extract<TrackedAgentAlert, { kind: "answer" }>,
	readMarks: Readonly<Record<string, AgentReadMarks | undefined>>,
): boolean {
	const agentMarks = Object.getOwnPropertyDescriptor(
		readMarks,
		alert.agentId,
	)?.value as AgentReadMarks | undefined;
	if (!agentMarks) return false;
	const readThrough = Object.getOwnPropertyDescriptor(
		agentMarks,
		alert.terminalEpoch,
	)?.value;
	return typeof readThrough === "number" && readThrough >= alert.turns;
}

/** Whether a kept Work message alert has been loaded, read through its seq,
 *  and has no open question waiting in its conversation on the same server. */
export function isKeptAlertSettled(
	alert: Extract<TrackedAgentAlert, { kind: "kept" }>,
	direct: DirectReadSnapshot,
): boolean {
	const row = direct.rows.find(
		(candidate) =>
			alert.profiles.has(candidate.profile) &&
			candidate.organization === alert.organization &&
			candidate.conversation === alert.conversation,
	);
	if (!row) return false;
	return (
		row.newestSeq >= alert.seq &&
		row.lastReadSeq >= alert.seq &&
		(row.asking ?? 0) === 0
	);
}

/** Whether a multi-message Work summary alert on `alert.profiles` is settled:
 *  its backend has a complete ready list (no unfetched pages), its anchor
 *  message is loaded and read with no open question, and no conversation on
 *  that backend has unread messages or open questions. */
export function isSummaryAlertSettled(
	alert: Extract<TrackedAgentAlert, { kind: "summary" }>,
	direct: DirectReadSnapshot,
): boolean {
	const complete = [...alert.profiles].some((profile) =>
		direct.completeProfiles.has(profile),
	);
	if (!complete) return false;
	const anchor = direct.rows.find(
		(candidate) =>
			alert.profiles.has(candidate.profile) &&
			candidate.organization === alert.organization &&
			candidate.conversation === alert.conversation,
	);
	if (
		!anchor ||
		anchor.newestSeq < alert.seq ||
		anchor.lastReadSeq < alert.seq ||
		(anchor.asking ?? 0) > 0
	) {
		return false;
	}
	return direct.rows
		.filter((candidate) => alert.profiles.has(candidate.profile))
		.every((candidate) => candidate.unread === 0 && (candidate.asking ?? 0) === 0);
}

/** Handle for an alert whose notification dispatch is under way. */
export interface TrackedAlertHandle {
	/** Completes tracking once dispatch returns. Pass `false` when the
	 *  notification was not shown (suppressed, disabled, muted, or failed). */
	finish(shown: boolean): void;
}

export interface AgentAlertWithdrawalPorts {
	readWait(): WaitSettlementSnapshot;
	readMarks(): Readonly<Record<string, AgentReadMarks | undefined>>;
	readDirect(): DirectReadSnapshot;
	/** Subscribes to attention and read-mark changes; returns stop. */
	subscribeAttention(listener: () => void): () => void;
	/** Keeps personal-workspace direct watches open (even while the window is
	 *  hidden) and subscribes to their updates while kept alerts are tracked. */
	watchDirect(listener: () => void): () => void;
	withdraw(eventIds: readonly string[]): void;
	maxTracked?: number;
}

interface TrackedEntry {
	alert: TrackedAgentAlert;
	shown: boolean;
	inFlight: number;
	settled: boolean;
	/** For `limit` alerts: whether the agent has been observed in its stopped
	 *  or waiting state, preventing withdrawal on stale pre-limit `"working"`. */
	seenLimitState: boolean;
	/** For `summary` alerts: each matching profile's `started` read counter when
	 *  tracking began, so a summary only settles after a post-summary read on
	 *  its own server starts and completes. */
	startedProfileReads: Map<string, number>;
}

function isDirectAlert(alert: TrackedAgentAlert): boolean {
	return alert.kind === "kept" || alert.kind === "summary";
}

/** States where a manual single-agent limit stop still stands, including
 *  Claude's `terminal_dialog` limit when `limitsReached` omits a reset (#4724). */
function isLimitStoppedState(state: AgentDisplayState | undefined): boolean {
	return state === "limit" || state === "error" || state === "input";
}

function isLimitAlertSettled(
	entry: TrackedEntry & { alert: Extract<TrackedAgentAlert, { kind: "limit" }> },
	snapshot: WaitSettlementSnapshot,
): boolean {
	const current = snapshot.displayStates[entry.alert.agentId];
	if (current === undefined || current === "unknown") return false;
	if (entry.alert.waiting) {
		if (current !== "working") {
			entry.seenLimitState = true;
			return false;
		}
		return entry.seenLimitState;
	}
	// A limited agent put to rest streams "exited" before recovery facts arrive.
	if (current === "exited") return false;
	if (isLimitStoppedState(current)) {
		entry.seenLimitState = true;
		return false;
	}
	return entry.seenLimitState;
}

function hasPostSummaryRead(
	entry: TrackedEntry & { alert: Extract<TrackedAgentAlert, { kind: "summary" }> },
	direct: DirectReadSnapshot,
): boolean {
	for (const profile of entry.alert.profiles) {
		if (!direct.completeProfiles.has(profile)) continue;
		const completed = direct.profileReads?.[profile]?.completed ?? 0;
		const startedAtBegin = entry.startedProfileReads.get(profile) ?? 0;
		if (completed > startedAtBegin) return true;
	}
	return false;
}

/** Pure, bounded desktop alert withdrawal controller. Tracks at most
 *  `maxTracked` delivered alerts and withdraws each as soon as its matter is
 *  settled. Direct-conversation background watching is held only while at least
 *  one kept or summary alert is tracked. */
export function createAgentAlertWithdrawal(ports: AgentAlertWithdrawalPorts) {
	const limit = ports.maxTracked ?? MAX_TRACKED_AGENT_ALERTS;
	const entries = new Map<string, TrackedEntry>();
	let directCount = 0;
	let stopAttention: (() => void) | undefined;
	let stopDirect: (() => void) | undefined;
	let running = false;

	const syncDirectWatch = () => {
		if (!running || directCount === 0) {
			stopDirect?.();
			stopDirect = undefined;
			return;
		}
		if (!stopDirect) {
			stopDirect = ports.watchDirect(recheck);
		}
	};

	const removeEntry = (eventId: string) => {
		const existing = entries.get(eventId);
		if (!existing) return;
		entries.delete(eventId);
		if (isDirectAlert(existing.alert)) {
			directCount = Math.max(0, directCount - 1);
		}
	};

	const initialSeenLimitState = (alert: TrackedAgentAlert): boolean => {
		if (alert.kind !== "limit") return false;
		const current = ports.readWait().displayStates[alert.agentId];
		if (current === undefined || current === "unknown") return false;
		return alert.waiting ? current !== "working" : isLimitStoppedState(current);
	};

	const snapshotProfileReads = (alert: TrackedAgentAlert): Map<string, number> => {
		const started = new Map<string, number>();
		if (alert.kind !== "summary") return started;
		const reads = ports.readDirect().profileReads;
		for (const profile of alert.profiles) {
			started.set(profile, reads?.[profile]?.started ?? 0);
		}
		return started;
	};

	const isSettled = (
		entry: TrackedEntry,
		wait: WaitSettlementSnapshot | undefined,
		marks: Readonly<Record<string, AgentReadMarks | undefined>> | undefined,
		direct: DirectReadSnapshot | undefined,
	): boolean => {
		switch (entry.alert.kind) {
			case "wait":
				return wait !== undefined && isWaitAlertSettled(entry.alert, wait);
			case "limit":
				return (
					wait !== undefined &&
					isLimitAlertSettled(
						entry as TrackedEntry & {
							alert: Extract<TrackedAgentAlert, { kind: "limit" }>;
						},
						wait,
					)
				);
			case "answer":
				return marks !== undefined && isAnswerAlertSettled(entry.alert, marks);
			case "kept":
				return direct !== undefined && isKeptAlertSettled(entry.alert, direct);
			case "summary":
				return (
					direct !== undefined &&
					hasPostSummaryRead(
						entry as TrackedEntry & {
							alert: Extract<TrackedAgentAlert, { kind: "summary" }>;
						},
						direct,
					) &&
					isSummaryAlertSettled(entry.alert, direct)
				);
		}
	};

	const recheck = () => {
		if (!running || entries.size === 0) return;
		let wait: WaitSettlementSnapshot | undefined;
		let marks: Readonly<Record<string, AgentReadMarks | undefined>> | undefined;
		let direct: DirectReadSnapshot | undefined;
		const withdrawn: string[] = [];
		for (const [eventId, entry] of [...entries]) {
			if (entry.alert.kind === "wait" || entry.alert.kind === "limit") {
				wait ??= ports.readWait();
			} else if (entry.alert.kind === "answer") {
				marks ??= ports.readMarks();
			} else {
				direct ??= ports.readDirect();
			}
			if (!isSettled(entry, wait, marks, direct)) continue;
			entry.settled = true;
			removeEntry(eventId);
			withdrawn.push(eventId);
		}
		syncDirectWatch();
		if (withdrawn.length > 0) ports.withdraw(withdrawn);
	};

	const noopHandle: TrackedAlertHandle = {
		finish: () => {},
	};

	const finishFor = (eventId: string, entry: TrackedEntry): TrackedAlertHandle => {
		let finished = false;
		return {
			finish: (shown: boolean) => {
				if (finished) return;
				finished = true;
				entry.inFlight = Math.max(0, entry.inFlight - 1);
				if (shown) entry.shown = true;
				if (entries.get(eventId) !== entry) return;
				if (!entry.shown && entry.inFlight === 0) {
					removeEntry(eventId);
					syncDirectWatch();
					return;
				}
				if (shown && !entry.settled) {
					recheck();
				}
			},
		};
	};

	return {
		start() {
			if (running) return;
			running = true;
			stopAttention = ports.subscribeAttention(recheck);
			syncDirectWatch();
		},
		stop() {
			if (!running) return;
			running = false;
			stopAttention?.();
			stopAttention = undefined;
			stopDirect?.();
			stopDirect = undefined;
			entries.clear();
			directCount = 0;
		},
		/** Begins tracking `alert` before its system notification dispatches,
		 *  so a settlement arriving while dispatch is in flight withdraws it
		 *  immediately (`notification_withdrawal.rs` holds early withdrawals).
		 *  Duplicate dispatches for the same `eventId` (e.g. aliased SSH feeds)
		 *  share the existing entry rather than clobbering a shown alert. */
		begin(alert: TrackedAgentAlert): TrackedAlertHandle {
			if (!running || !alert.eventId) return noopHandle;
			const existing = entries.get(alert.eventId);
			if (existing) {
				existing.inFlight += 1;
				if (
					(existing.alert.kind === "kept" || existing.alert.kind === "summary") &&
					existing.alert.kind === alert.kind
				) {
					const merged = new Set([...existing.alert.profiles, ...alert.profiles]);
					existing.alert = { ...existing.alert, profiles: merged };
					if (alert.kind === "summary") {
						const reads = ports.readDirect().profileReads;
						for (const profile of alert.profiles) {
							if (!existing.startedProfileReads.has(profile)) {
								existing.startedProfileReads.set(
									profile,
									reads?.[profile]?.started ?? 0,
								);
							}
						}
					}
				}
				return finishFor(alert.eventId, existing);
			}
			const entry: TrackedEntry = {
				alert,
				shown: false,
				inFlight: 1,
				settled: false,
				seenLimitState: initialSeenLimitState(alert),
				startedProfileReads: snapshotProfileReads(alert),
			};
			entries.set(alert.eventId, entry);
			if (isDirectAlert(alert)) directCount += 1;
			while (entries.size > limit) {
				const oldest = entries.keys().next().value;
				if (oldest === undefined) break;
				removeEntry(oldest);
			}
			syncDirectWatch();
			return finishFor(alert.eventId, entry);
		},
		recheck,
		/** Number of currently tracked alerts (for tests). */
		size: () => entries.size,
	};
}

function readAppWaitSnapshot(): WaitSettlementSnapshot {
	const state = useAgentAttention.getState();
	if (!state?.displayStates) return { displayStates: {} };
	return {
		displayStates: listedDisplayStates(state),
		episodeIds: state.episodeIds,
		episodeKinds: state.episodeKinds,
	};
}

/** Whether a wait episode on `agentId` is already settled in this window's
 *  authoritative attention state (e.g. settled while an async check awaited). */
export function isAppWaitAlertSettled(
	agentId: string,
	wait: AgentWaitAlertKind,
	eventId: string,
): boolean {
	return isWaitAlertSettled(
		{ kind: "wait", eventId, agentId, wait },
		readAppWaitSnapshot(),
	);
}

/** Whether a manual limit stop on `agentId` has already cleared in this
 *  window's authoritative attention state (treating `"limit"`, `"error"`,
 *  Claude `terminal_dialog` `"input"`, and resting `"exited"` as active). */
export function isAppLimitAlertSettled(agentId: string): boolean {
	const current = readAppWaitSnapshot().displayStates[agentId];
	if (current === undefined || current === "unknown" || current === "exited") {
		return false;
	}
	return !isLimitStoppedState(current);
}

function readAppDirectSnapshot(): DirectReadSnapshot {
	const list = directConversations();
	const { rows, sources } = list.getState();
	const completeProfiles = new Set<string>();
	const profileReads: Record<string, ProfileReadProgress> = {};
	for (const source of sources) {
		if (source.state === "ready" && source.next === undefined) {
			completeProfiles.add(source.profile);
		}
		if (typeof list.readProgress === "function") {
			profileReads[source.profile] = list.readProgress(source.profile);
		}
	}
	return {
		rows: rows.map((row) => ({
			profile: row.source.profile,
			organization: list.workspaceOf(row.source.profile)?.organization,
			conversation: row.conversation,
			newestSeq: row.newest.seq,
			lastReadSeq: row.lastReadSeq,
			unread: row.unread,
			asking: row.asking,
		})),
		completeProfiles,
		profileReads,
	};
}

/** Whether `alert` is already monotonically read in this window's authoritative
 *  state before dispatch (so showing and immediately withdrawing it can be
 *  skipped). Applies only to `answer` and `kept` alerts. */
export function isAppAlertAlreadyRead(alert: TrackedAgentAlert): boolean {
	if (alert.kind === "answer") {
		return isAnswerAlertSettled(
			alert,
			useAgentAttention.getState()?.readMarks ?? {},
		);
	}
	if (alert.kind === "kept") {
		return isKeptAlertSettled(alert, readAppDirectSnapshot());
	}
	return false;
}

const appWithdrawal = createAgentAlertWithdrawal({
	readWait: readAppWaitSnapshot,
	readMarks: () => useAgentAttention.getState()?.readMarks ?? {},
	readDirect: readAppDirectSnapshot,
	subscribeAttention: (listener) =>
		useAgentAttention.subscribe((state, previous) => {
			if (
				state.displayStates !== previous.displayStates ||
				state.episodeIds !== previous.episodeIds ||
				state.episodeKinds !== previous.episodeKinds ||
				state.readMarks !== previous.readMarks ||
				state.restingSince !== previous.restingSince ||
				state.restingAfterFailure !== previous.restingAfterFailure ||
				state.recoveryUnknown !== previous.recoveryUnknown ||
				state.recoveryFaults !== previous.recoveryFaults ||
				state.waitsForLead !== previous.waitsForLead ||
				state.heavyTurnWaits !== previous.heavyTurnWaits ||
				state.recoveryWaits !== previous.recoveryWaits
			) {
				listener();
			}
		}),
	watchDirect: (listener) => {
		const stopWatch = watchDirectConversations({ background: true });
		const stopDirect = directConversations().subscribe(listener);
		return () => {
			stopDirect();
			stopWatch();
		};
	},
	withdraw: (eventIds) => void systemWithdraw(eventIds),
});

let leases = 0;

/** Holds the window's single agent alert withdrawal runtime while an alerting
 *  service is installed. Stops and clears tracked state when the last lease
 *  is released. */
export function holdAgentAlertWithdrawal(): () => void {
	let released = false;
	leases += 1;
	if (leases === 1) appWithdrawal.start();
	return () => {
		if (released) return;
		released = true;
		leases = Math.max(0, leases - 1);
		if (leases === 0) appWithdrawal.stop();
	};
}

/** Begins tracking one desktop alert in the window's withdrawal runtime, if
 *  active. No-op when no alerting service holds a lease. */
export function beginTrackingAgentAlert(
	alert: TrackedAgentAlert,
): TrackedAlertHandle {
	return appWithdrawal.begin(alert);
}

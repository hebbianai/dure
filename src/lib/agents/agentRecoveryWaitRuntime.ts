// What each Agent's backend recovery does without a person, as it reports it:
// when an Agent continues by itself after its usage limit resets, and in which
// terminal it moves an Agent's expired sign-in to another account. The
// backend's recovery owns both; every window keeps the latest list of every
// backend that owns an Agent and publishes the merged facts to its own
// attention store, where the state model, the needs-person authority and the
// Agent rows read them, as each window reads its Chat Agents' runtime tiers.
// Facts this window has not heard yet are not known, which is not "nothing":
// the store says which. Panes never poll, and nothing here starts, stops or
// answers a recovery; a change made from here, such as a pin, asks for a
// read now (`refreshAgentRecovery`) instead of waiting for the backstop.
import {
	HELD_FOR_UNSENT_TEXT,
	type RecoveryFault,
	type RecoveryFaultOver,
	type RecoveryHold,
	type RecoveryLimitReached,
	type SignedOutSwitch,
} from "@/lib/agents/accountRecoveryContract";
import {
	type AgentRecoveryFacts,
	useAgentAttention,
} from "@/lib/agents/agentAttentionStore";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import { agentRuntimeTransitionBackendProfileId } from "@/lib/agents/agentRuntimeProfileSwitch";
import {
	type AgentDisplayState,
	isFailedDisplayState,
	type RestingAfterFailure,
} from "@/lib/agents/agentStateModel";
import { PROVIDER_IDS } from "@/lib/agents/providerCatalog";
import { recoveryMovesAccounts } from "@/lib/agents/providers";
import { createAccountRecoveryClient, type RecoverySnapshot } from "@/lib/ipc/dureAccountRecovery";
import { type RestingAgents, readRestingAgents } from "@/lib/ipc/dureAgentResting";
import { readHeavyTurns } from "@/lib/ipc/dureHeavyTurns";
import type { HeavyTurnWait } from "@/lib/work/heavyTurnWait";
import { noticeProfiles } from "@/lib/agents/agentBackendProfile";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { isLocalBackendAwaited, onLocalBackendUp } from "@/lib/platform/previousBackend";
import { agentKey } from "@/lib/work/conversationList";
import { type AppState, useStore } from "@/store";
import type { Agent, Provider } from "@/types";

/** A wait begins when a limit stops a turn and ends when recovery moves on,
 * and a sign-out move follows the pool and its attempt, none of which any
 * client is told about, so a slow backstop reads every backend's list. It is
 * one small read per backend. */
export const RECOVERY_WAIT_REFRESH_MS = 15_000;

/** The Host gets a pass to decide what to do with a stop
 * (limit_stop.rs, DECIDES_WITHIN_MS). Chat may still be waiting for a
 * usage reading after that, so Work can report the stop alone. */
const LIMIT_DECISION_MS = 30_000;

/** How many failed reads in a row a backend's last lists outlive: a backend
 * that is busy, restarting or switching generations still speaks for its
 * Agents meanwhile. One that keeps failing past them, or never answers,
 * reports nothing, and its Agents read as their Hosts show them. */
export const RECOVERY_FAILED_READS_KEPT = 2;

/** What one read asks a backend: its recovery's lists, and since when each of
 * its Agents rests (#3928), absent where the backend can't say. */
export interface BackendAgentLists extends RecoverySnapshot {
	readonly resting?: RestingAgents;
	readonly heavyTurnWaits?: Readonly<Record<string, HeavyTurnWait>>;
}

/** What this window last heard from one backend. */
export interface BackendRecoveryReport {
	/** The lists its last read that succeeded returned. */
	readonly lists?: BackendAgentLists;
	/** Agent id → login when the read began. A wait cannot follow a move. */
	readonly covers: ReadonlyMap<string, string | undefined>;
	/** When this server first reported each terminal or Chat stop. */
	readonly listedSince?: ReadonlyMap<string, number>;
	/** Stops old enough at the start of this read for Work to mention. */
	readonly settledLimits?: Set<string>;
	/** Reads that failed in a row since. */
	readonly failures: number;
	/** A refresh between polls failed. It does not spend a retained read. */
	readonly stale?: boolean;
}

function coversAgent(report: BackendRecoveryReport, agent: Agent): boolean {
	return report.covers.has(agent.id) && report.covers.get(agent.id) === agentCredentialReferenceId(agent);
}

type RecoveryWaitState = Pick<AppState, "agents" | "projects"> & {
	workProfiles?: string[];
	displayStates?: Readonly<Record<string, AgentDisplayState>>;
};

type RefreshListener = (backendProfileId?: string) => void;
const refreshListeners = new Set<RefreshListener>();

/** Read one backend's lists again now, in this window: something here just
 * changed what it reports, such as an Agent's pin, so its rows and the phone
 * show it without waiting for the next refresh. */
export function refreshAgentRecovery(backendProfileId?: string): void {
	for (const listener of refreshListeners) listener(backendProfileId);
}

/** Whether a session ended that showed an error. Its backend may have put it
 * to rest, and only its list says so and that its last turn had failed: read
 * that at once, so the Agent is not away from the person's lists meanwhile. */
export function endedOnError(
	previous: Readonly<Record<string, AgentDisplayState>>,
	next: Readonly<Record<string, AgentDisplayState>>,
): boolean {
	return previous !== next && Object.keys(next).some((id) => next[id] === "exited" && isFailedDisplayState(previous[id]));
}

export interface AgentRecoveryWaitRuntimeDependencies {
	readState: () => RecoveryWaitState;
	/** Called when the Agents or the projects they belong to change. */
	subscribe: (listener: () => void) => () => void;
	readWaits: (backendProfileId: string) => Promise<BackendAgentLists>;
	/** Whether that backend is known not to be there yet: what it owns stays
	 * unknown then, however many reads fail (#4418). */
	awaited: (backendProfileId: string) => boolean;
	publish: (facts: AgentRecoveryFacts) => void;
	/** Called with a backend to read again now (`refreshAgentRecovery`). */
	subscribeRefresh: (listener: RefreshListener, onLimits: (began: string[], ended: string[]) => void) => () => void;
	setInterval: (
		listener: () => void,
		intervalMs: number,
	) => ReturnType<typeof setInterval>;
	clearInterval: (timer: ReturnType<typeof setInterval>) => void;
}

const defaultDependencies: AgentRecoveryWaitRuntimeDependencies = {
	readState: () => {
		const { agents, projects } = useStore.getState();
		const profiles = noticeProfiles({ agents }, directConversations().getState().sources);
		return { agents, projects, workProfiles: [...profiles], displayStates: useAgentAttention.getState().displayStates };
	},
	subscribe: (listener) =>
		useStore.subscribe((state, previous) => {
			if (
				state.agents !== previous.agents ||
				state.projects !== previous.projects
			) {
				listener();
			}
		}),
	readWaits: async (backendProfileId) => {
		const [lists, resting, heavyTurns] = await Promise.all([
			createAccountRecoveryClient(backendProfileId).waits(),
			// A failed read fails both, so who rests is kept as long as the
			// waits are, and no resting Agent reads as ended meanwhile.
			readRestingAgents(backendProfileId),
			// Advisory turn waits stay isolated so a non-durable heavy_turn.list
			// refusal (e.g. `recovering` during handoff) never clears recovery or
			// resting state.
			readHeavyTurns(backendProfileId).catch(() => undefined),
		]);
		return {
			...lists,
			...(resting ? { resting } : {}),
			...(heavyTurns ? { heavyTurnWaits: heavyTurns.waitingByAgent } : {}),
		};
	},
	awaited: isLocalBackendAwaited,
	publish: (facts) => useAgentAttention.getState().setRecoveryFacts(facts),
	subscribeRefresh: (listener, onLimits) => {
		refreshListeners.add(listener);
		const stopEnds = useAgentAttention.subscribe((state, previous) => {
			const before = previous.displayStates;
			const after = state.displayStates;
			if (before === after) return;
			const began = Object.keys(after).filter((id) => after[id] === "limit" && before[id] !== "limit");
			const ended = Object.keys(before).filter((id) => before[id] === "limit" && after[id] !== "limit");
			if (began.length || ended.length) onLimits(began, ended);
			if (endedOnError(before, after)) listener();
		});
		const stopUps = onLocalBackendUp(() => listener(LOCAL_BACKEND_PROFILE));
		return () => {
			refreshListeners.delete(listener);
			stopEnds();
			stopUps();
		};
	},
	setInterval: (listener, intervalMs) => setInterval(listener, intervalMs),
	clearInterval: (timer) => clearInterval(timer),
};

/** The backend profile that owns the Agent's runtime, and so its recovery:
 * the same route a runtime change or a Chat turn takes. */
export function agentRecoveryBackendProfileId(
	agent: Agent,
	projects: RecoveryWaitState["projects"],
): string | undefined {
	return agentRuntimeTransitionBackendProfileId(
		agent,
		projects.find((project) => project.id === agent.projectId),
	);
}

/** Each Agent recovery can continue, with the backend profile that owns it. */
function agentProfiles(state: RecoveryWaitState) {
	const profiles = new Map<string, [Agent, string]>();
	for (const agent of state.agents) {
		const profileId = agentRecoveryBackendProfileId(agent, state.projects);
		if (profileId) profiles.set(agentKey(profileId, agent.id), [agent, profileId]);
	}
	return [...profiles.values()];
}

/** The backend profiles whose waits this window reads, in a stable order. */
export function recoveryWaitProfiles(state: RecoveryWaitState): string[] {
	return [...new Set([...agentProfiles(state).map(([, profile]) => profile), ...(state.workProfiles ?? [])])].sort();
}

/** Each Agent's facts, by Agent id. A fact counts only from the backend that
 * owns the Agent, so a list never speaks for another backend's Agents. An
 * Agent whose backend has not answered for it yet is unknown. */
export function mergeRecoveryWaits(
	state: RecoveryWaitState,
	reported: ReadonlyMap<string, BackendRecoveryReport>,
): AgentRecoveryFacts {
	const facts = {
		waits: {} as Record<string, number>,
		signedOutSwitches: {} as Record<string, SignedOutSwitch>,
		unknown: {} as Record<string, true>,
	} satisfies AgentRecoveryFacts;
	const limitRecovery: NonNullable<AgentRecoveryFacts["limitRecovery"]> = {};
	const held: Record<string, RecoveryHold> = {};
	const movesHeldForText: Record<string, true> = {};
	const kept: Record<string, boolean> = {};
	const limitsReached: Record<string, RecoveryLimitReached> = {};
	const chatLimits: Record<string, RecoveryLimitReached> = {};
	const waitedLimits: Record<string, RecoveryLimitReached> = {};
	const resumesOn: Record<string, Provider> = {};
	const faults: Record<string, RecoveryFault> = {};
	const faultsOver: Record<string, RecoveryFaultOver | null> = {};
	const restingSince: Record<string, number> = {};
	const restingAfterFailure: Record<string, RestingAfterFailure> = {};
	const heavyTurnWaits: Record<string, HeavyTurnWait> = {};
	const profiles = agentProfiles(state);
	// Keep the existing single owner for consumers indexed by id alone.
	const rowOwners = new Map(profiles.map(([agent, profile]) => [agent.id, profile]));
	for (const [agent, profileId] of profiles) {
		const agentId = agent.id;
		const report = reported.get(profileId);
		// A backend that keeps failing reports nothing.
		if (report && report.failures > RECOVERY_FAILED_READS_KEPT) continue;
		if (!report?.lists || !coversAgent(report, agent)) {
			if (rowOwners.get(agentId) === profileId) facts.unknown[agentId] = true;
			continue;
		}
		const wait = report.lists.waits.find((entry) => entry.agentId === agentId);
		const fault = report.lists.faults?.find((entry) => entry.agentId === agentId);
		const limit = report.lists.limitsReached?.find((entry) => entry.agentId === agentId);
		const chat = report.lists.chatLimitsReached?.find((entry) => entry.agentId === agentId);
		// Work compares logins across servers. A retained answer or a wait
		// after a passing fault says nothing about retrying a usage limit.
		if (report.failures === 0 && !report.stale && !fault) {
			limitRecovery[agentId] = {
				...limitRecovery[agentId],
				[profileId]: wait?.resumeAtMs ?? (report.settledLimits?.has(agentId) ? "stopped" : null),
			};
		}
		if (rowOwners.get(agentId) !== profileId) continue;
		const since = report.lists.resting?.since[agentId];
		if (since !== undefined) restingSince[agentId] = since;
		const failed = report.lists.resting?.afterFailure[agentId];
		if (failed) restingAfterFailure[agentId] = failed;
		const heavyWait = report.lists.heavyTurnWaits?.[agentId];
		if (heavyWait) heavyTurnWaits[agentId] = heavyWait;
		if (wait) facts.waits[agentId] = wait.resumeAtMs;
		const on = report.lists.resumeOn?.find((entry) => entry.attemptId === wait?.attemptId);
		const resumesWith = PROVIDER_IDS.find((id) => id === on?.providerId);
		if (resumesWith) resumesOn[agentId] = resumesWith;
		if (wait && fault) faults[agentId] = fault;
		const hold = report.lists.held?.find((entry) => entry.agentId === agentId);
		if (hold?.held === HELD_FOR_UNSENT_TEXT) movesHeldForText[agentId] = true;
		else if (wait && hold) held[agentId] = hold.held;
		// A backend that predates `kept` keeps only the Agents it pinned.
		const keeps = report.lists.kept ?? report.lists.pinned;
		// Passing-fault classification (`faultProviders` / `faultsOver`) covers
		// terminal Agents whose Host reports `provider_error`; Chat Agents' own
		// backend activity stream settles their passing faults directly.
		if (
			agent.interactionProfile?.kind !== "structured_protocol" &&
			report.lists.faultProviders?.includes(agent.provider)
		)
			faultsOver[agentId] = report.lists.faultsOver?.find((entry) => entry.agentId === agentId) ?? null;
		// Nothing to keep an Agent from where recovery never moves it.
		if (keeps && recoveryMovesAccounts(agent.provider))
			kept[agentId] = keeps.includes(agentId);
		const move = report.lists.signedOutSwitches.find(
			(entry) => entry.agentId === agentId,
		);
		if (move) facts.signedOutSwitches[agentId] = move;
		if (limit) limitsReached[agentId] = limit;
		if (chat) chatLimits[agentId] = chat;
		const waited = report.lists.waitedLimits?.find((entry) => entry.agentId === agentId);
		if (waited) waitedLimits[agentId] = waited;
	}
	// A server can offer a group without any of its agents in this window.
	const limitMoves = recoveryWaitProfiles(state).flatMap((profile) => {
		const report = reported.get(profile);
		return report?.failures === 0 ? report.lists?.limitMoves ?? [] : [];
	});
	// Each absent when it names no Agent, so facts without them stay as
	// they were.
	return {
		...facts,
		...(Object.keys(limitRecovery).length ? { limitRecovery } : {}),
		...(limitMoves.length ? { limitMoves } : {}),
		...(Object.keys(held).length ? { held } : {}),
		...(Object.keys(movesHeldForText).length ? { movesHeldForText } : {}),
		...(Object.keys(kept).length ? { kept } : {}),
		...(Object.keys(limitsReached).length ? { limitsReached } : {}),
		...(Object.keys(chatLimits).length ? { chatLimits } : {}),
		...(Object.keys(waitedLimits).length ? { waitedLimits } : {}),
		...(Object.keys(resumesOn).length ? { resumesOn } : {}),
		...(Object.keys(faults).length ? { faults } : {}),
		...(Object.keys(faultsOver).length ? { faultsOver } : {}),
		...(Object.keys(restingSince).length ? { restingSince } : {}),
		...(Object.keys(restingAfterFailure).length ? { restingAfterFailure } : {}),
		...(Object.keys(heavyTurnWaits).length ? { heavyTurnWaits } : {}),
	};
}

export function installAgentRecoveryWaitRuntime(
	deps: AgentRecoveryWaitRuntimeDependencies = defaultDependencies,
): () => void {
	let disposed = false;
	const reported = new Map<string, BackendRecoveryReport>();
	const inflight = new Map<string, Set<string>>();
	const displayedSince = new Map<string, number>();
	// Backends asked for again while a read was under way: that read may
	// have begun before the change, so another follows it.
	const again = new Set<string>();

	const publish = () => {
		if (!disposed) deps.publish(mergeRecoveryWaits(deps.readState(), reported));
	};

	// A backend not heard from yet, and one whose last answer predates an
	// Agent it owns, is read now. One whose last read failed waits for the
	// next refresh, so failures in a row stay one refresh apart.
	const readUnknown = () => {
		if (disposed) return;
		for (const [agent, profileId] of agentProfiles(deps.readState())) {
			const report = reported.get(profileId);
			if (!report || (report.failures === 0 && !coversAgent(report, agent))) {
				read(profileId);
			}
		}
		publish();
	};

	// `asked`: between two refreshes, so its failure is not one of those in a
	// row a backend's lists outlive.
	const read = (profileId: string, asked = false) => {
		if (inflight.has(profileId)) return;
		const state = deps.readState();
		const covers = new Map(
			agentProfiles(state)
				.filter(([, owner]) => owner === profileId)
				.map(([agent]) => [agent.id, agentCredentialReferenceId(agent)] as const),
		);
		const startedAt = Date.now();
		const settledLimits = new Set<string>();
		for (const id of covers.keys()) {
			// A display state has no backend identity. Duplicates need a
			// stop listed by the owning server.
			if (state.displayStates?.[id] !== "limit") continue;
			if (state.agents.filter((agent) => agent.id === id).length !== 1) continue;
			const since = displayedSince.get(id) ?? startedAt;
			displayedSince.set(id, since);
			if (startedAt - since >= LIMIT_DECISION_MS) settledLimits.add(id);
		}
		inflight.set(profileId, settledLimits);
		// A read that throws before its promise counts as a failed read.
		void Promise.resolve()
			.then(() => deps.readWaits(profileId))
			.then(
				(lists) => {
					const previous = reported.get(profileId);
					const listedSince = new Map<string, number>();
					for (const { agentId, terminalEpoch, attentionId } of [
						...(lists.limitsReached ?? []), ...(lists.chatLimitsReached ?? []),
					]) {
						if (!covers.has(agentId)) continue;
						const key = JSON.stringify([agentId, covers.get(agentId), terminalEpoch, attentionId]);
						const since = previous?.listedSince?.get(key) ?? Date.now();
						listedSince.set(key, since);
						// The server can name a new turn even when the display
						// stayed at "limit" throughout. Its identity takes priority.
						if (startedAt - since >= LIMIT_DECISION_MS) settledLimits.add(agentId);
						else settledLimits.delete(agentId);
					}
					reported.set(profileId, { lists, covers, settledLimits, listedSince, failures: 0 });
				},
				// A backend that cannot be reached, or that predates the list,
				// keeps what it last said for a while, then says nothing.
				() => {
					const previous = reported.get(profileId);
					if (asked && previous) {
						reported.set(profileId, { ...previous, stale: true });
						return;
					}
					const failed = (previous?.failures ?? 0) + 1;
					const failures = deps.awaited(profileId) ? Math.min(failed, RECOVERY_FAILED_READS_KEPT) : failed;
					reported.set(
						profileId,
						previous?.lists && failures <= RECOVERY_FAILED_READS_KEPT
							? { ...previous, failures }
							: { covers: new Map(), failures },
					);
				},
			)
			.finally(() => {
				inflight.delete(profileId);
				if (again.delete(profileId)) read(profileId, true);
				readUnknown();
			});
	};

	const refresh = () => {
		if (disposed) return;
		const profiles = recoveryWaitProfiles(deps.readState());
		for (const profileId of reported.keys()) {
			if (!profiles.includes(profileId)) reported.delete(profileId);
		}
		for (const profileId of profiles) read(profileId);
		publish();
	};

	// Agent records change often: the lists in hand are merged again, and
	// only an Agent no answer covers yet needs a read now.
	const unsubscribe = deps.subscribe(readUnknown);
	const request: RefreshListener = (profileId) => {
		if (profileId === undefined) return refresh();
		if (disposed || !recoveryWaitProfiles(deps.readState()).includes(profileId))
			return;
		if (inflight.has(profileId)) again.add(profileId);
		else read(profileId, true);
	};
	const unsubscribeRefresh = deps.subscribeRefresh(request, (began, ended) => {
		// An agent can return to the limit before the next poll, even
		// while a read from its previous stop is still in flight.
		for (const id of ended) {
			displayedSince.delete(id);
			for (const report of reported.values()) report.settledLimits?.delete(id);
			for (const limits of inflight.values()) limits.delete(id);
		}
		for (const id of began) displayedSince.set(id, Date.now());
		if (ended.length) publish();
	});
	const timer = deps.setInterval(refresh, RECOVERY_WAIT_REFRESH_MS);
	refresh();

	return () => {
		if (disposed) return;
		unsubscribe();
		unsubscribeRefresh();
		deps.clearInterval(timer);
		deps.publish({ waits: {}, signedOutSwitches: {}, unknown: {} });
		disposed = true;
	};
}

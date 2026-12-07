// What each Agent's backend recovery does without a person, as it reports it:
// when an Agent continues by itself after its usage limit resets, and in which
// terminal it moves an Agent's expired sign-in to another account. The
// backend's recovery owns both; every window keeps the latest list of every
// backend that owns an Agent and publishes the merged facts to its own
// attention store, where the state model, the needs-person authority and the
// Agent rows read them, as each window reads its Chat Agents' runtime tiers.
// Facts this window has not heard yet are not known, which is not "nothing":
// the store says which. Panes never poll, and nothing here starts, stops or
// answers a recovery.
import type {
	RecoveryHold,
	RecoveryWaits,
	SignedOutSwitch,
} from "@/lib/agents/accountRecoveryContract";
import {
	type AgentRecoveryFacts,
	useAgentAttention,
} from "@/lib/agents/agentAttentionStore";
import { agentRuntimeTransitionBackendProfileId } from "@/lib/agents/agentRuntimeProfileSwitch";
import { createAccountRecoveryClient } from "@/lib/ipc/dureAccountRecovery";
import { type AppState, useStore } from "@/store";

/** A wait begins when a limit stops a turn and ends when recovery moves on,
 * and a sign-out move follows the pool and its attempt, none of which any
 * client is told about, so a slow backstop reads every backend's list. It is
 * one small read per backend. */
export const RECOVERY_WAIT_REFRESH_MS = 15_000;

/** How many failed reads in a row a backend's last lists outlive: a backend
 * that is busy, restarting or switching generations still speaks for its
 * Agents meanwhile. One that keeps failing past them, or never answers,
 * reports nothing, and its Agents read as their Hosts show them. */
export const RECOVERY_FAILED_READS_KEPT = 2;

/** What this window last heard from one backend. */
export interface BackendRecoveryReport {
	/** The lists its last read that succeeded returned. */
	readonly lists?: RecoveryWaits;
	/** The Agents that read speaks for: those the backend owned as it began.
	 * One that arrived later is not known yet. */
	readonly covers: ReadonlySet<string>;
	/** Reads that failed in a row since. */
	readonly failures: number;
}

type RecoveryWaitState = Pick<AppState, "agents" | "projects">;

export interface AgentRecoveryWaitRuntimeDependencies {
	readState: () => RecoveryWaitState;
	/** Called when the Agents or the projects they belong to change. */
	subscribe: (listener: () => void) => () => void;
	readWaits: (backendProfileId: string) => Promise<RecoveryWaits>;
	publish: (facts: AgentRecoveryFacts) => void;
	setInterval: (
		listener: () => void,
		intervalMs: number,
	) => ReturnType<typeof setInterval>;
	clearInterval: (timer: ReturnType<typeof setInterval>) => void;
}

const defaultDependencies: AgentRecoveryWaitRuntimeDependencies = {
	readState: () => useStore.getState(),
	subscribe: (listener) =>
		useStore.subscribe((state, previous) => {
			if (
				state.agents !== previous.agents ||
				state.projects !== previous.projects
			) {
				listener();
			}
		}),
	readWaits: (backendProfileId) =>
		createAccountRecoveryClient(backendProfileId).waits(),
	publish: (facts) => useAgentAttention.getState().setRecoveryFacts(facts),
	setInterval: (listener, intervalMs) => setInterval(listener, intervalMs),
	clearInterval: (timer) => clearInterval(timer),
};

/** Each Agent recovery can continue, with the backend profile that owns its
 * runtime: the same route a runtime change or a Chat turn takes. */
function agentProfiles(state: RecoveryWaitState): Map<string, string> {
	const profiles = new Map<string, string>();
	for (const agent of state.agents) {
		const profileId = agentRuntimeTransitionBackendProfileId(
			agent,
			state.projects.find((project) => project.id === agent.projectId),
		);
		if (profileId) profiles.set(agent.id, profileId);
	}
	return profiles;
}

/** The backend profiles whose waits this window reads, in a stable order. */
export function recoveryWaitProfiles(state: RecoveryWaitState): string[] {
	return [...new Set(agentProfiles(state).values())].sort();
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
	const held: Record<string, RecoveryHold> = {};
	for (const [agentId, profileId] of agentProfiles(state)) {
		const report = reported.get(profileId);
		// A backend that keeps failing reports nothing.
		if (report && report.failures > RECOVERY_FAILED_READS_KEPT) continue;
		if (!report?.lists || !report.covers.has(agentId)) {
			facts.unknown[agentId] = true;
			continue;
		}
		const wait = report.lists.waits.find((entry) => entry.agentId === agentId);
		if (wait) facts.waits[agentId] = wait.resumeAtMs;
		const hold = report.lists.held?.find((entry) => entry.agentId === agentId);
		if (wait && hold) held[agentId] = hold.held;
		const move = report.lists.signedOutSwitches.find(
			(entry) => entry.agentId === agentId,
		);
		if (move) facts.signedOutSwitches[agentId] = move;
	}
	// Absent when no Agent is held, so facts without holds stay as they were.
	return Object.keys(held).length ? { ...facts, held } : facts;
}

export function installAgentRecoveryWaitRuntime(
	deps: AgentRecoveryWaitRuntimeDependencies = defaultDependencies,
): () => void {
	let disposed = false;
	const reported = new Map<string, BackendRecoveryReport>();
	const inflight = new Set<string>();

	const publish = () => {
		if (!disposed) deps.publish(mergeRecoveryWaits(deps.readState(), reported));
	};

	// A backend not heard from yet, and one whose last answer predates an
	// Agent it owns, is read now. One whose last read failed waits for the
	// next refresh, so failures in a row stay one refresh apart.
	const readUnknown = () => {
		if (disposed) return;
		for (const [agentId, profileId] of agentProfiles(deps.readState())) {
			const report = reported.get(profileId);
			if (!report || (report.failures === 0 && !report.covers.has(agentId))) {
				read(profileId);
			}
		}
		publish();
	};

	const read = (profileId: string) => {
		if (inflight.has(profileId)) return;
		inflight.add(profileId);
		const covers = new Set(
			[...agentProfiles(deps.readState())]
				.filter(([, owner]) => owner === profileId)
				.map(([agentId]) => agentId),
		);
		// A read that throws before its promise counts as a failed read.
		void Promise.resolve()
			.then(() => deps.readWaits(profileId))
			.then(
				(lists) => {
					reported.set(profileId, { lists, covers, failures: 0 });
				},
				// A backend that cannot be reached, or that predates the list,
				// keeps what it last said for a while, then says nothing.
				() => {
					const previous = reported.get(profileId);
					const failures = (previous?.failures ?? 0) + 1;
					reported.set(
						profileId,
						previous?.lists && failures <= RECOVERY_FAILED_READS_KEPT
							? { ...previous, failures }
							: { covers: new Set(), failures },
					);
				},
			)
			.finally(() => {
				inflight.delete(profileId);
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
	const timer = deps.setInterval(refresh, RECOVERY_WAIT_REFRESH_MS);
	refresh();

	return () => {
		if (disposed) return;
		unsubscribe();
		deps.clearInterval(timer);
		deps.publish({ waits: {}, signedOutSwitches: {}, unknown: {} });
		disposed = true;
	};
}

// What the main window vouches for about the Host sessions, held by the
// other windows.
//
// Only the main window observes the Agents' Host sessions: its semantic
// observer and exact inspection hold the observations, and it records the
// exits the Host reports. Another workspace window has neither, so there a
// live Agent reads Status unavailable, an ended one never reads Exited, and
// neither shows its conversation (#820, #819). The main window publishes
// what it vouches for, and every other window holds that as its own
// observations, which lapse once the main window stops repeating it.

import {
	createSampledSessionAgentRuntimeObservations,
	type SessionAgentRuntimeSample,
} from "@/lib/sessions/runtime/sampledSessionAgentRuntimeObservations";
import {
	hasSessionAgentRuntimeObservation,
	type SessionAgentRuntimeObservation,
	type SessionRuntimeStoreSlice,
} from "@/lib/sessions/runtime/sessionRuntimeStoreSlice";
import type { Agent } from "@/types";

/** What the main window vouches for at one moment. */
export interface MirroredAgentRuntime {
	/** Each Host runtime state a current observation there substantiates. */
	readonly observed: readonly SessionAgentRuntimeSample[];
	/** The Host-bound Agents whose exit it recorded. */
	readonly exitedAgentIds: readonly string[];
}

type MirroredAgentRuntimeSource = Pick<
	SessionRuntimeStoreSlice,
	"agentActivity" | "sessionAgentRuntimeState" | "sessionAgentRuntimeObservers"
> & {
	readonly agents: readonly Pick<Agent, "id" | "runtimeBinding">[];
};

/** What a window's store vouches for: the runtime states its own
 * observations substantiate, and the exits recorded for Agents bound to a
 * managed Host session, the only ones another window cannot learn alone. */
export function mirroredAgentRuntime(
	source: MirroredAgentRuntimeSource,
): MirroredAgentRuntime {
	const observed: SessionAgentRuntimeSample[] = [];
	for (const [sessionId, state] of Object.entries(
		source.sessionAgentRuntimeState,
	)) {
		const observers = source.sessionAgentRuntimeObservers[sessionId];
		if (hasSessionAgentRuntimeObservation(state, observers)) {
			observed.push({ sessionId, state });
		}
	}
	const exitedAgentIds = source.agents.flatMap((agent) =>
		agent.runtimeBinding?.runtime === "hmux_managed_v1" &&
		source.agentActivity[agent.id] === "exited"
			? [agent.id]
			: [],
	);
	return { observed, exitedAgentIds };
}

/** Whether two readings of the same store vouch for the same facts. Store
 * states keep their identity until they change. */
export function sameMirroredAgentRuntime(
	left: MirroredAgentRuntime,
	right: MirroredAgentRuntime,
): boolean {
	return (
		left.observed.length === right.observed.length &&
		left.observed.every(
			(sample, index) =>
				sample.sessionId === right.observed[index]?.sessionId &&
				sample.state === right.observed[index]?.state,
		) &&
		left.exitedAgentIds.length === right.exitedAgentIds.length &&
		left.exitedAgentIds.every((id, index) => id === right.exitedAgentIds[index])
	);
}

export interface MirroredAgentRuntimeObservations {
	/** Holds what the main window vouches for now: an observation for each
	 * state, released for every session it no longer names, and each exit it
	 * newly names recorded once. */
	apply(runtime: MirroredAgentRuntime): void;
	/** Releases every held observation. Recorded exits stay, as the main
	 * window's own do. */
	releaseAll(): void;
}

export function createMirroredAgentRuntimeObservations(options: {
	begin(sessionId: string): SessionAgentRuntimeObservation;
	recordExit(agentId: string): void;
	/** How long the latest publication vouches for what it holds. */
	freshnessMs: number;
}): MirroredAgentRuntimeObservations {
	const observations = createSampledSessionAgentRuntimeObservations({
		begin: options.begin,
		freshnessMs: options.freshnessMs,
	});
	let recordedExits: ReadonlySet<string> = new Set();
	return {
		apply(runtime) {
			observations.publishPass(runtime.observed);
			// An exit is recorded as it arrives, so a later state this window
			// observes itself is not overwritten by a repeat of the same exit.
			for (const agentId of runtime.exitedAgentIds) {
				if (!recordedExits.has(agentId)) options.recordExit(agentId);
			}
			recordedExits = new Set(runtime.exitedAgentIds);
		},
		releaseAll: observations.releaseAll,
	};
}

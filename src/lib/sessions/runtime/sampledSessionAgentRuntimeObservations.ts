// Observation lifetimes held from periodic samples of the Host's runtime state.
//
// A semantic stream is the live source of an Agent's Host state. While it
// reconnects, for example after attach timeouts under load, the state it
// retained is unobserved and the Agent reads Status unavailable, even though
// an exact inspection a few seconds old proves the same generation alive
// (#819). A sampler holds an observation for each session its latest
// complete pass sampled and publishes through it. The observation lapses once
// passes stop arriving.

import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import type { SessionAgentRuntimeObservation } from "@/lib/sessions/runtime/sessionRuntimeStoreSlice";

/** One session's Host runtime state, as a complete pass sampled it. */
export interface SessionAgentRuntimeSample {
	readonly sessionId: string;
	readonly state: HmuxAgentRuntimeState;
}

export interface SampledSessionAgentRuntimeObservations {
	/** Applies one complete pass. It holds and publishes each sample, releases
	 * every session the pass did not sample, and restarts the freshness window. */
	publishPass(samples: readonly SessionAgentRuntimeSample[]): void;
	/** Releases every held observation. */
	releaseAll(): void;
}

interface HeldObservation {
	readonly observation: SessionAgentRuntimeObservation;
	readonly terminalEpoch: string;
}

export function createSampledSessionAgentRuntimeObservations(options: {
	begin(sessionId: string): SessionAgentRuntimeObservation;
	/** How long the latest pass vouches for what it sampled. Absent where the
	 * caller releases the observations itself once passes stop. */
	freshnessMs?: number;
}): SampledSessionAgentRuntimeObservations {
	const held = new Map<string, HeldObservation>();
	let lapse: ReturnType<typeof setTimeout> | undefined;

	const release = (sessionId: string) => {
		held.get(sessionId)?.observation.dispose();
		held.delete(sessionId);
	};
	const releaseAll = () => {
		globalThis.clearTimeout(lapse);
		lapse = undefined;
		for (const sessionId of [...held.keys()]) release(sessionId);
	};
	// An observation vouches for one generation. The next generation's starts
	// before the previous one is released, so the session is never briefly
	// unobserved.
	const hold = ({ sessionId, state }: SessionAgentRuntimeSample) => {
		const previous = held.get(sessionId);
		if (previous?.terminalEpoch === state.terminalEpoch) {
			previous.observation.publish(state);
			return;
		}
		const observation = options.begin(sessionId);
		observation.publish(state);
		previous?.observation.dispose();
		held.set(sessionId, { observation, terminalEpoch: state.terminalEpoch });
	};

	return {
		publishPass(samples) {
			const sampled = new Set(samples.map((sample) => sample.sessionId));
			for (const sessionId of [...held.keys()]) {
				if (!sampled.has(sessionId)) release(sessionId);
			}
			for (const sample of samples) hold(sample);
			globalThis.clearTimeout(lapse);
			lapse =
				held.size > 0 && options.freshnessMs !== undefined
					? globalThis.setTimeout(releaseAll, options.freshnessMs)
					: undefined;
		},
		releaseAll,
	};
}

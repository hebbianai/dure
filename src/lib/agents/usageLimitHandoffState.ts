type HandoffResult =
	| { readonly kind: "pending" }
	/** `continues`: the switch's receipt says the new account goes on with the
	 * stopped turn. A backend that doesn't do so yet says nothing. */
	| { readonly kind: "completed"; readonly continues: boolean }
	| { readonly kind: "failed"; readonly error: string };

interface HandoffAttempt {
	readonly agentId: string;
	readonly failureAtMs: number;
}

interface HandoffEpisode {
	readonly attempt: HandoffAttempt;
	readonly result: HandoffResult;
}

// Client presentation and attempt deduplication only. The canonical runtime
// transition remains the authority for changing accounts.
const episodes = new Map<string, HandoffEpisode>();
const listeners = new Set<() => void>();
let revision = 0;

function publish() {
	revision += 1;
	for (const listener of listeners) listener();
}

export const usageLimitHandoffState = {
	subscribe(listener: () => void): () => void {
		listeners.add(listener);
		return () => {
			listeners.delete(listener);
		};
	},
	revision: () => revision,
	read(agentId: string, failureAtMs: number): HandoffEpisode | undefined {
		const episode = episodes.get(agentId);
		return episode && episode.attempt.failureAtMs >= failureAtMs
			? episode
			: undefined;
	},
	begin(
		agentId: string,
		failureAtMs: number,
	): HandoffAttempt | undefined {
		const prior = episodes.get(agentId);
		if (
			prior &&
			(prior.attempt.failureAtMs > failureAtMs ||
				(prior.attempt.failureAtMs === failureAtMs &&
					prior.result.kind !== "failed"))
		)
			return undefined;
		const attempt = { agentId, failureAtMs };
		episodes.set(agentId, { attempt, result: { kind: "pending" } });
		publish();
		return attempt;
	},
	settle(attempt: HandoffAttempt, result: HandoffResult): void {
		// A delayed response from an older failure cannot overwrite its successor.
		if (episodes.get(attempt.agentId)?.attempt !== attempt) return;
		episodes.set(attempt.agentId, { attempt, result });
		publish();
	},
	/** The agent now runs where the attempt for `failureAtMs` asked, though
	 * the attempt ended in an error: under way or not learnt of in time, it
	 * got there by itself, or the person took it there. The failure is
	 * answered, as a receipt would have said, with no word of the turn going
	 * on (#2662). */
	arrived(agentId: string, failureAtMs: number): void {
		const episode = episodes.get(agentId);
		if (
			episode?.attempt.failureAtMs !== failureAtMs ||
			episode.result.kind !== "failed"
		)
			return;
		episodes.set(agentId, {
			attempt: episode.attempt,
			result: { kind: "completed", continues: false },
		});
		publish();
	},
};

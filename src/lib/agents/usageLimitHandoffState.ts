import { isMoveAtLimit, isOccupiedFolderFailure, switchAsksFirst, switchFailurePasses } from "@/lib/agents/accountSwitchFailure";
import type { AgentCredentialTransitionResult } from "@/lib/agents/agentCredentialTransition";

type HandoffResult =
	| { readonly kind: "pending" }
	/** `continues`: the switch's receipt says the new account goes on with the
	 * stopped turn. A backend that doesn't do so yet says nothing. */
	| { readonly kind: "completed"; readonly continues: boolean }
	/** It waits for the agent's rest (#3902); the agent's runtime owns it. */
	| { readonly kind: "waits" }
	/** `passes`: the same move may work a moment later. */
	| { readonly kind: "failed"; readonly error: string; readonly passes?: true };

/** Where an attempt asked to move the agent: its provider and login. */
export interface HandoffTarget {
	readonly provider: string;
	readonly credentialId: string;
}

interface HandoffAttempt {
	readonly agentId: string;
	readonly failureAtMs: number;
	readonly target?: HandoffTarget;
}

interface HandoffEpisode {
	readonly attempt: HandoffAttempt;
	readonly result: HandoffResult;
	/** The logins whose folders couldn't take the agent after this failure, so
	 * that every surface offers another one. */
	readonly refused?: readonly HandoffTarget[];
	/** What the failed attempt before this one left, for one with `refused`:
	 * it stands again when this one is given up. */
	readonly before?: HandoffEpisode;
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
	/** `target`: where the attempt asks to move the agent, so that its
	 * arrival there can answer the failure when the attempt can't. An attempt
	 * that names none, such as one that keeps the login, leaves the last
	 * one's: that move may still get there. */
	begin(
		agentId: string,
		failureAtMs: number,
		target?: HandoffTarget,
	): HandoffAttempt | undefined {
		const prior = episodes.get(agentId);
		if (
			prior &&
			(prior.attempt.failureAtMs > failureAtMs ||
				(prior.attempt.failureAtMs === failureAtMs &&
					prior.result.kind !== "failed"))
		)
			return undefined;
		const goesTo =
			target ??
			(prior?.attempt.failureAtMs === failureAtMs
				? prior.attempt.target
				: undefined);
		const attempt = {
			agentId,
			failureAtMs,
			...(goesTo && { target: goesTo }),
		};
		const before = prior?.attempt.failureAtMs === failureAtMs && prior.refused ? prior : undefined;
		episodes.set(agentId, {
			attempt,
			result: { kind: "pending" },
			...(before && { refused: before.refused, before }),
		});
		publish();
		return attempt;
	},
	settle(attempt: HandoffAttempt, result: HandoffResult, folderTaken = false): void {
		// A delayed response from an older failure cannot overwrite its successor.
		const episode = episodes.get(attempt.agentId);
		if (episode?.attempt !== attempt) return;
		const refused =
			folderTaken && attempt.target ? [...(episode.refused ?? []), attempt.target] : episode.refused;
		episodes.set(attempt.agentId, { attempt, result, ...(refused && { refused }) });
		publish();
	},
	/** The agent runs on `at`, where its latest attempt asked, though that
	 * attempt ended in an error: under way or not learnt of in time, it got
	 * there by itself, or the person took it there. Its failure is answered,
	 * as a receipt would have said, with no word of the turn going on
	 * (#2662). */
	arrived(agentId: string, at: HandoffTarget): void {
		const episode = episodes.get(agentId);
		const target = episode?.attempt.target;
		if (
			episode?.result.kind !== "failed" ||
			target?.provider !== at.provider ||
			target.credentialId !== at.credentialId
		)
			return;
		episodes.set(agentId, {
			attempt: episode.attempt,
			result: { kind: "completed", continues: false },
		});
		publish();
	},
	/** Takes up the failure whose last move failed, for a move that names
	 * none, such as the account menu's. */
	beginAgain(
		agentId: string,
		target?: HandoffTarget,
	): HandoffAttempt | undefined {
		const prior = episodes.get(agentId);
		return prior?.result.kind === "failed"
			? this.begin(agentId, prior.attempt.failureAtMs, target)
			: undefined;
	},
	/** Runs an account move and records how it answered the attempt. One that
	 * asks its person first answered nothing yet, so the attempt is given up
	 * and what stood before it with refused logins stands again, unless they
	 * `confirmed` it already; without an attempt the move runs
	 * alone. One that finds the other provider still at its limit answered
	 * nothing either: the agent waits as it did. */
	async settleBy(
		attempt: HandoffAttempt | undefined,
		perform: () => Promise<AgentCredentialTransitionResult>,
		confirmed = false,
	): Promise<AgentCredentialTransitionResult> {
		if (!attempt) return perform();
		try {
			const result = await perform();
			this.settle(
				attempt,
				result.kind === "completed"
					? {
							kind: "completed",
							continues: result.runtime?.continuesTurnStoppedBy !== undefined,
						}
					: { kind: "waits" },
			);
			return result;
		} catch (error) {
			if (isMoveAtLimit(error) || (!confirmed && switchAsksFirst(error))) {
				const episode = episodes.get(attempt.agentId);
				if (episode?.attempt === attempt) {
					if (episode.before) episodes.set(attempt.agentId, episode.before);
					else episodes.delete(attempt.agentId);
					publish();
				}
			} else
				this.settle(
					attempt,
					{
						kind: "failed",
						error: error instanceof Error ? error.message : String(error),
						...(switchFailurePasses(error) && { passes: true }),
					},
					isOccupiedFolderFailure(error),
				);
			throw error;
		}
	},
};

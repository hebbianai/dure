import { carryUnsentToContinuation } from "@/lib/sessions/recovery/continuedConversationDrafts";
import {
	continuingAgents,
	sharedConversations,
	withConversationNameMoved,
} from "@/lib/sessions/recovery/conversationContinuation";
import {
	continuationProof,
	proveContinuation,
	useContinuationProofs,
} from "@/lib/sessions/recovery/conversationContinuationProof";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** Moves a conversation's name, and what a person left unsent in it, to the
 * Agent that continues it, once its Host proves that it does. The main window
 * runs this for every Agent, shown or not: `dure ls` and messages read the
 * same names. What a pane or the Work view shows follows there
 * (useFollowConversation). */
export function installConversationContinuationRuntime(
	prove: (agent: Agent) => void = proveContinuation,
): () => void {
	let agents: readonly Agent[] = [];
	let shared: readonly (readonly Agent[])[] = [];
	const run = () => {
		const state = useStore.getState();
		if (state.agents !== agents) {
			agents = state.agents;
			shared = sharedConversations(agents);
		}
		for (const sharing of shared) {
			const ended = sharing.filter(
				({ id }) => state.agentActivity[id] === "exited",
			);
			const [anyEnded] = ended;
			const continuing = anyEnded ? continuingAgents(state, anyEnded.id) : [];
			const [next] = continuing;
			if (continuing.length !== 1 || !next) continue;
			prove(next);
			const { proofs } = useContinuationProofs.getState();
			if (continuationProof(proofs, next) !== "proven") continue;
			const endedIds = new Set(ended.map(({ id }) => id));
			for (const endedId of endedIds) carryUnsentToContinuation(endedId, next);
			useStore.setState((current) => {
				const named = withConversationNameMoved(
					current.agents,
					endedIds,
					next.id,
				);
				return named === current.agents
					? current
					: { agents: named as Agent[] };
			});
		}
	};
	run();
	const stops = [
		useStore.subscribe((state, previous) => {
			if (
				state.agents !== previous.agents ||
				state.agentActivity !== previous.agentActivity ||
				state.sessionAgentRuntimeState !== previous.sessionAgentRuntimeState ||
				// A draft that was moving between windows can go now.
				state.chatDraftMoves !== previous.chatDraftMoves
			) {
				run();
			}
		}),
		useContinuationProofs.subscribe(run),
	];
	return () => {
		for (const stop of stops) stop();
	};
}

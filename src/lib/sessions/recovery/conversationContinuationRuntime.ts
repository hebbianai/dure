import { carryUnsentToContinuation } from "@/lib/sessions/recovery/continuedConversationDrafts";
import {
	continuingAgents,
	conversationNameMove,
	sharedConversations,
	withConversationNameMoved,
	withViewCarried,
} from "@/lib/sessions/recovery/conversationContinuation";
import {
	checkConversationWriter,
	conversationWriterCheck,
	useConversationWriterChecks,
} from "@/lib/sessions/recovery/conversationWriterCheck";
import {
	continuationProof,
	proveContinuation,
	useContinuationProofs,
} from "@/lib/sessions/recovery/conversationContinuationProof";
import {
	recordContinuation,
	useContinuedConversations,
} from "@/lib/sessions/recovery/continuedConversations";
import { useStore } from "@/store";
import type { Agent, AgentActivity } from "@/types";

/** A Run's own name is read from its backend after it started. Until then it
 * may still have one to move. */
const awaitsRunName = (agent: Agent) =>
	agent.canonicalSpawn !== undefined &&
	agent.nameSupplied === undefined &&
	!agent.displayName?.trim();

/** A move to another account ends this session first and starts the next one
 * after, so an ending this app saw is asked about again with nothing open. */
const ASK_AGAIN_AFTER_MS = [15_000, 60_000] as const;

/** Moves a conversation's name, and what a person left unsent in it, to the
 * Agent that continues it, once its Host proves that it does. The main window
 * runs this for every Agent, shown or not: `dure ls` and messages read the
 * same names. What a pane or the Work view shows follows there
 * (useFollowConversation). */
export function installConversationContinuationRuntime(
	prove: (agent: Agent) => void = proveContinuation,
	check: typeof checkConversationWriter = checkConversationWriter,
): () => void {
	let agents: readonly Agent[] = [];
	let shared: readonly (readonly Agent[])[] = [];
	// One after another: after a restart every ended Agent is asked about, and
	// what a person looks at asks for itself (useConversationContinuation).
	let asked = Promise.resolve();
	const queued = new Set<string>();
	const timers = new Set<ReturnType<typeof setTimeout>>();
	const askAgain = (ended: Agent) => {
		for (const after of ASK_AGAIN_AFTER_MS) {
			const timer = setTimeout(() => {
				timers.delete(timer);
				const state = useStore.getState();
				const agent = state.agents.find(({ id }) => id === ended.id);
				if (
					agent?.sessionId === ended.sessionId &&
					continuingAgents(state, agent.id).length === 0
				) {
					asked = asked.then(() => check(agent, { again: true }));
				}
			}, after);
			timers.add(timer);
		}
	};
	const checkWriters = (
		state: ReturnType<typeof useStore.getState>,
		before: Readonly<Record<string, AgentActivity>> = {},
	) => {
		const { checks } = useConversationWriterChecks.getState();
		for (const agent of state.agents) {
			if (
				state.agentActivity[agent.id] !== "exited" ||
				conversationWriterCheck(checks, agent) !== "checking" ||
				continuingAgents(state, agent.id).length > 0
			) {
				continue;
			}
			const ending = `${agent.id}\0${agent.sessionId}`;
			if (queued.has(ending)) continue;
			queued.add(ending);
			asked = asked.then(() => check(agent));
			// After a restart old endings arrive as changes too. Only a session
			// that was known to run has just ended.
			if (before[agent.id] !== undefined) askAgain(agent);
		}
	};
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
			const { agents: before } = useStore.getState();
			const { continued } = useContinuedConversations.getState();
			const move = conversationNameMove(before, endedIds, next.id, continued);
			const viewed = withViewCarried(before, endedIds, next.id, continued);
			const named = move ? withConversationNameMoved(viewed, move) : viewed;
			// Recorded before the Agents change, because that change runs this
			// again: a continuation moves a name once.
			recordContinuation(
				endedIds,
				next.id,
				new Set(before.map(({ id }) => id)),
				(id) => ended.some((agent) => agent.id === id && awaitsRunName(agent)),
				move,
			);
			if (named !== before) useStore.setState({ agents: named as Agent[] });
		}
	};
	run();
	checkWriters(useStore.getState());
	const stops = [
		useStore.subscribe((state, previous) => {
			// A session that ends is when its conversation may have gone on in
			// one this app does not list.
			if (state.agentActivity !== previous.agentActivity) {
				checkWriters(state, previous.agentActivity);
			}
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
		for (const timer of timers) clearTimeout(timer);
	};
}

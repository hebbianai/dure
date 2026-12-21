import { useEffect } from "react";
import { useRunningConversationPeers } from "@/components/sessions/useRunningConversationPeers";
import {
	continuationProof,
	proveContinuation,
	useContinuationProofs,
} from "@/lib/sessions/recovery/conversationContinuationProof";
import {
	type ConversationWriterHolder,
	checkConversationWriter,
	conversationWriterCheck,
	conversationWriterHolder,
	conversationWriterRevision,
	conversationWriterSubject,
	useConversationWriterChecks,
} from "@/lib/sessions/recovery/conversationWriterCheck";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** Where an Agent's conversation goes on, for every surface that shows it:
 * - `none`: nobody else runs it.
 * - `checking`: whether another session does is not answered yet. Offer
 *   nothing meanwhile.
 * - `held`: another session claims or runs it, and the app could not list its
 *   Agent. `holder` is set when that session is running on this computer and
 *   Sessions can show it; absent while a create only holds its pre-start claim.
 * - `certain`: the Agent's own session ended and exactly one Agent goes on
 *   with it, by its Host's own word. A surface switches to it by itself.
 * - `named`: anything less. A surface names the Agent and a person decides. */
export type ConversationContinuation =
	| { readonly state: "none" | "checking"; readonly checkRevision?: number }
	| {
			readonly state: "held";
			readonly checkRevision?: number;
			readonly holder?: ConversationWriterHolder;
	  }
	| {
			readonly state: "certain" | "named";
			readonly agentId: string;
			readonly name: string;
			readonly checkRevision?: number;
	  };

/** How often a surface in view asks again. A move to another account ends this
 * session first and starts the next one after, and a session the app could not
 * list may end or become listable. One ledger read. */
const WRITER_RECHECK_MS = 15_000;

/** `watching` is for the one follower of a surface, while a person can see it:
 * it asks at once, and again from time to time. Everyone else reads the same
 * answer, and one nobody sees waits. */
export function useConversationContinuation(
	agent: Agent | undefined,
	watching = false,
): ConversationContinuation {
	const peers = useRunningConversationPeers(agent);
	const [peer] = peers;
	const ended = useStore((state) =>
		agent ? state.agentActivity[agent.id] === "exited" : false,
	);
	const single = ended && peers.length === 1 ? peer?.agentId : undefined;
	const next = useStore((state) =>
		single ? state.agents.find(({ id }) => id === single) : undefined,
	);
	useEffect(() => {
		if (next) proveContinuation(next);
	}, [next]);
	const proof = useContinuationProofs(({ proofs }) =>
		next ? continuationProof(proofs, next) : undefined,
	);
	const alone = agent && ended && !peer ? agent : undefined;
	const check = useConversationWriterChecks(({ checks }) =>
		alone ? conversationWriterCheck(checks, alone) : "clear",
	);
	const holder = useConversationWriterChecks(({ holders }) =>
		alone ? conversationWriterHolder(holders, alone) : undefined,
	);
	const checkRevision = useConversationWriterChecks(({ revisions }) =>
		alone ? conversationWriterRevision(revisions, alone) : 0,
	);
	const aloneId = alone?.id;
	const subject = alone && conversationWriterSubject(alone);
	useEffect(() => {
		if (!watching || !subject) return;
		const ask = () => {
			const now = useStore.getState().agents.find(({ id }) => id === aloneId);
			if (now) void checkConversationWriter(now, { again: true });
		};
		ask();
		const recheck = setInterval(ask, WRITER_RECHECK_MS);
		return () => clearInterval(recheck);
	}, [watching, aloneId, subject]);
	if (!peer) {
		if (check === "checking") return { state: "checking", checkRevision };
		if (check === "claimed") return { state: "held", checkRevision };
		if (check === "held") {
			return { state: "held", checkRevision, ...(holder ? { holder } : {}) };
		}
		return { state: "none", checkRevision };
	}
	if (proof === "checking") return { state: "checking", checkRevision };
	return { state: proof === "proven" ? "certain" : "named", ...peer, checkRevision };
}

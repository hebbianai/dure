import { useEffect } from "react";
import { useRunningConversationPeers } from "@/components/sessions/useRunningConversationPeers";
import {
	continuationProof,
	proveContinuation,
	useContinuationProofs,
} from "@/lib/sessions/recovery/conversationContinuationProof";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** Where an Agent's conversation goes on, for every surface that shows it:
 * - `none`: no other Agent runs it.
 * - `checking`: one does, and its Host has not said yet that it is this
 *   conversation. Offer nothing meanwhile.
 * - `certain`: the Agent's own session ended and exactly one Agent goes on
 *   with it, by its Host's own word. A surface switches to it by itself.
 * - `named`: anything less. A surface names the Agent and a person decides. */
export type ConversationContinuation =
	| { readonly state: "none" | "checking" }
	| {
			readonly state: "certain" | "named";
			readonly agentId: string;
			readonly name: string;
	  };

const NONE: ConversationContinuation = { state: "none" };
const CHECKING: ConversationContinuation = { state: "checking" };

export function useConversationContinuation(
	agent: Agent | undefined,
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
	if (!peer) return NONE;
	if (proof === "checking") return CHECKING;
	return { state: proof === "proven" ? "certain" : "named", ...peer };
}

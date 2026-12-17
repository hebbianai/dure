import { create } from "zustand";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import type { Agent } from "@/types";

/** The Agents a surface of this window switched to by itself and that run on
 * another account than the one before: the note says so once. */
export const useContinuedConversationNotes = create<{
	readonly agentIds: ReadonlySet<string>;
}>(() => ({ agentIds: new Set() }));

/** Notes that `next` goes on with `ended`'s conversation. On the same account
 * nothing a person has to know has changed. */
export function noteContinuedConversation(ended: Agent, next: Agent): void {
	if (agentCredentialReferenceId(ended) === agentCredentialReferenceId(next)) {
		return;
	}
	useContinuedConversationNotes.setState(({ agentIds }) => ({
		agentIds: new Set(agentIds).add(next.id),
	}));
}

export function dismissContinuedConversation(agentId: string): void {
	useContinuedConversationNotes.setState((state) => {
		if (!state.agentIds.has(agentId)) return state;
		const agentIds = new Set(state.agentIds);
		agentIds.delete(agentId);
		return { agentIds };
	});
}

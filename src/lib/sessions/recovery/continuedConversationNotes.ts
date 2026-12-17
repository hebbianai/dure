import { create } from "zustand";

/** The Agents a surface of this window switched to by itself, until someone
 * has read it: the note says once that the conversation went on there. */
export const useContinuedConversationNotes = create<{
	readonly agentIds: ReadonlySet<string>;
}>(() => ({ agentIds: new Set() }));

export function noteContinuedConversation(agentId: string): void {
	useContinuedConversationNotes.setState(({ agentIds }) => ({
		agentIds: new Set(agentIds).add(agentId),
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

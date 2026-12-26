import { create } from "zustand";

/** The Agent whose project move the window's dialog shows; each opening is a
 * dialog of its own, so nothing of an earlier move stays in it. */
export const useAgentProjectMoveRequest = create<{ agentId: string | null; opening: number }>(() => ({
	agentId: null,
	opening: 0,
}));

export const openAgentProjectMove = (agentId: string) =>
	useAgentProjectMoveRequest.setState(({ opening }) => ({ agentId, opening: opening + 1 }));

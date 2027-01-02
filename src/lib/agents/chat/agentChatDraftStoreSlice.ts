import { reduceAgentChatDraftMove } from "./agentChatDraftMove";
import type {
	AgentChatDraft,
	AgentChatDraftIdentity,
	AgentChatDraftStoreSlice,
} from "./agentChatDraftTypes";
import { chatDraftIsEmpty, handedOverDraftText } from "./workMessageDraft";

export type {
	AgentChatDraft,
	AgentChatDraftIdentity,
	AgentChatDraftStoreSlice,
} from "./agentChatDraftTypes";

/** Between a draft that was handed over and what the composer already held. */
export const CHAT_DRAFT_SEPARATOR = "\n\n";

export const EMPTY_CHAT_DRAFT: AgentChatDraft = { text: "", attachments: [] };

/** `next`, without what was said of `current` where it says another thing. */
function withRefusalOfSameDraft(current: AgentChatDraft, next: AgentChatDraft): AgentChatDraft {
	if (
		!next.refusal ||
		next.refusal !== current.refusal ||
		(next.text === current.text &&
			next.attachments === current.attachments &&
			next.workMessage === current.workMessage)
	)
		return next;
	const { refusal: _said, ...changed } = next;
	return changed;
}

export function agentChatDraftKey(identity: AgentChatDraftIdentity): string {
	return JSON.stringify([
		identity.backendProfileId,
		identity.interactionSessionId,
	]);
}

/** Whether a composer that rendered at `epoch` may still edit or send this
 * Agent's draft: no move between windows holds it, and no move has finished
 * since — every finished move bumps the epoch, so a render from before it
 * must not write into the draft that moved. */
export function agentChatDraftEditable(
	state: Pick<AgentChatDraftStoreSlice, "chatDraftMoves" | "chatDraftEpochs">,
	agentId: string,
	epoch: number,
): boolean {
	return (
		!state.chatDraftMoves[agentId] &&
		(state.chatDraftEpochs[agentId] ?? 0) === epoch
	);
}

export function createAgentChatDraftStoreSlice(
	set: (
		update: (
			state: AgentChatDraftStoreSlice,
		) => Partial<AgentChatDraftStoreSlice>,
	) => void,
): AgentChatDraftStoreSlice {
	return {
		chatDrafts: {},
		chatDraftEpochs: {},
		chatDraftMoves: {},
		chatDraftMoveReceipts: {},
		applyChatDraftMove: (operation) =>
			set((state) => {
				const update = reduceAgentChatDraftMove(state, operation);
				if (!Object.keys(update).length) return update;
				const transfer =
					"packet" in operation
						? operation.packet.transfer
						: operation.transfer;
				const agentId = transfer.target.identity.agentId;
				return {
					...update,
					chatDraftEpochs: {
						...state.chatDraftEpochs,
						[agentId]: (state.chatDraftEpochs[agentId] ?? 0) + 1,
					},
				};
			}),
		updateChatDraft: (identity, update) =>
			set((state) => {
				if (state.chatDraftMoves[identity.agentId])
					throw new Error("The chat draft is moving between windows.");
				const key = agentChatDraftKey(identity);
				const drafts = state.chatDrafts[identity.agentId] ?? {};
				const current = drafts[key] ?? EMPTY_CHAT_DRAFT;
				const updated = update(current);
				if (updated === current) return {};
				const next = withRefusalOfSameDraft(current, updated);
				const remaining = { ...drafts };
				if (chatDraftIsEmpty(next)) delete remaining[key];
				else remaining[key] = next;
				const chatDrafts = { ...state.chatDrafts };
				if (Object.keys(remaining).length)
					chatDrafts[identity.agentId] = remaining;
				else delete chatDrafts[identity.agentId];
				return { chatDrafts };
			}),
		handOverChatDrafts: (fromAgentId, to) =>
			set((state) => {
				const held = Object.values(state.chatDrafts[fromAgentId] ?? {});
				if (
					held.length === 0 ||
					fromAgentId === to.agentId ||
					state.chatDraftMoves[fromAgentId] ||
					state.chatDraftMoves[to.agentId]
				) {
					return {};
				}
				const key = agentChatDraftKey(to);
				const drafts = [
					...held,
					state.chatDrafts[to.agentId]?.[key] ?? EMPTY_CHAT_DRAFT,
				];
				const { [fromAgentId]: _handedOver, ...others } = state.chatDrafts;
				return {
					chatDrafts: {
						...others,
						[to.agentId]: {
							...others[to.agentId],
							[key]: {
								text: drafts
									.map(handedOverDraftText)
									.filter((text) => text.trim() !== "")
									.join(CHAT_DRAFT_SEPARATOR),
								attachments: drafts.flatMap(({ attachments }) => attachments),
							},
						},
					},
					// The composer it came from must not write its copy back. The one it
					// goes to may be sending: its own text still clears after that.
					chatDraftEpochs: {
						...state.chatDraftEpochs,
						[fromAgentId]: (state.chatDraftEpochs[fromAgentId] ?? 0) + 1,
					},
				};
			}),
	};
}

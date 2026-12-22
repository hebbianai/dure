import { create } from "zustand";
import type { ChatMessageTarget } from "@/lib/agents/chat/chatMessageJump";

/** How long a pending jump waits for its conversation surface to mount before
 * expiring so an unmounted target never hijacks a later open. */
const CHAT_JUMP_WAITS_MS = 30_000;

export interface ChatMessageJumpRequest extends ChatMessageTarget {
	readonly id: number;
	readonly backendProfileId: string;
	readonly agentId: string;
	readonly interactionSessionId: string;
	readonly query: string;
	readonly accountScopeKey: string;
}

export interface ChatSearchReturnBanner {
	readonly backendProfileId: string;
	readonly interactionSessionId: string;
	readonly query: string;
	readonly accountScopeKey: string;
}

interface ChatMessageJumpState {
	jump: ChatMessageJumpRequest | null;
	returnBanner: ChatSearchReturnBanner | null;
	requestJump(
		input: Omit<ChatMessageJumpRequest, "id">,
	): ChatMessageJumpRequest;
	clearJump(id: number): void;
	dismissReturnBanner(): void;
	/** Drops any jump or return banner that belonged to another account scope. */
	reconcileAccountScope(accountScopeKey: string): void;
}

let nextJumpId = 0;

export const useChatMessageJumpStore = create<ChatMessageJumpState>((set) => ({
	jump: null,
	returnBanner: null,
	requestJump: (input) => {
		nextJumpId += 1;
		const jump: ChatMessageJumpRequest = { ...input, id: nextJumpId };
		const returnBanner: ChatSearchReturnBanner = {
			backendProfileId: input.backendProfileId,
			interactionSessionId: input.interactionSessionId,
			query: input.query,
			accountScopeKey: input.accountScopeKey,
		};
		set({ jump, returnBanner });
		setTimeout(() => {
			set((state) => (state.jump === jump ? { jump: null } : state));
		}, CHAT_JUMP_WAITS_MS);
		return jump;
	},
	clearJump: (id) =>
		set((state) => (state.jump?.id === id ? { jump: null } : state)),
	dismissReturnBanner: () => set({ returnBanner: null }),
	reconcileAccountScope: (accountScopeKey) =>
		set((state) => {
			const jumpStale =
				state.jump !== null && state.jump.accountScopeKey !== accountScopeKey;
			const bannerStale =
				state.returnBanner !== null &&
				state.returnBanner.accountScopeKey !== accountScopeKey;
			if (!jumpStale && !bannerStale) return state;
			return {
				jump: jumpStale ? null : state.jump,
				returnBanner: bannerStale ? null : state.returnBanner,
			};
		}),
}));

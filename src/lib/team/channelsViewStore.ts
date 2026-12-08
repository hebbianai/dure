// The Channels view's presentation state in this window: which
// organization and conversation it shows, and which side panel is open.
// It says what the view shows; it reads, acknowledges and changes nothing.
import { create } from "zustand";
import type { ConversationId, OrganizationId } from "@/lib/team/teamModel";

export type ChannelsPanel =
	| { kind: "thread"; root: number }
	| { kind: "members" }
	| null;

interface ChannelsViewState {
	organization: OrganizationId | null;
	/** The conversation last shown in each organization. */
	conversations: Readonly<Record<OrganizationId, ConversationId>>;
	panel: ChannelsPanel;
	selectOrganization(organization: OrganizationId): void;
	selectConversation(
		organization: OrganizationId,
		conversation: ConversationId,
	): void;
	openPanel(panel: ChannelsPanel): void;
}

export const useChannelsView = create<ChannelsViewState>((set) => ({
		organization: null,
		conversations: {},
		panel: null,
		selectOrganization: (organization) => set({ organization, panel: null }),
		selectConversation: (organization, conversation) =>
			set((state) => ({
				organization,
				conversations: { ...state.conversations, [organization]: conversation },
				panel: null,
			})),
		openPanel: (panel) => set({ panel }),
}));

// The Channels view's presentation state in this window: which
// organization and conversation it shows, which side panel is open, and
// whether the new-channel field is open. It says what the view shows; it
// reads, acknowledges and changes nothing. What is open says where it was
// opened: the view can go to another workspace or conversation by itself
// (one is gone, or never was chosen), and what was open stays behind.
import { create } from "zustand";
import type { ConversationKey, OrganizationId } from "@/lib/team/teamModel";

export type ChannelsPanel =
	| { kind: "thread"; conversation: ConversationKey; root: number }
	| { kind: "members"; conversation: ConversationKey }
	| null;

interface ChannelsViewState {
	organization: OrganizationId | null;
	/** The conversation last shown in each organization, keyed by the
	 * host's ids, so a Map. */
	conversations: ReadonlyMap<OrganizationId, ConversationKey>;
	panel: ChannelsPanel;
	/** Where the new-channel field is open in the sidebar. */
	creatingChannel: OrganizationId | null;
	selectOrganization(organization: OrganizationId): void;
	selectConversation(
		organization: OrganizationId,
		conversation: ConversationKey,
	): void;
	openPanel(panel: ChannelsPanel): void;
	setCreatingChannel(organization: OrganizationId | null): void;
	/** Holds on to what the view shows though nobody chose it, so that a
	 * workspace or a conversation that comes to be listed first takes no
	 * one's place. */
	stay(organization: OrganizationId, conversation: ConversationKey | undefined): void;
}

export const useChannelsView = create<ChannelsViewState>((set) => ({
	organization: null,
	conversations: new Map(),
	panel: null,
	creatingChannel: null,
	selectOrganization: (organization) =>
		set({ organization, panel: null, creatingChannel: null }),
	selectConversation: (organization, conversation) =>
		set((state) => ({
			organization,
			conversations: new Map(state.conversations).set(organization, conversation),
			panel: null,
		})),
	openPanel: (panel) => set({ panel }),
	setCreatingChannel: (creatingChannel) => set({ creatingChannel }),
	stay: (organization, conversation) =>
		set((state) => {
			const held = state.conversations.get(organization);
			if (state.organization === organization && (conversation === undefined || held === conversation)) return state;
			return {
				organization,
				conversations: conversation
					? new Map(state.conversations).set(organization, conversation)
					: state.conversations,
			};
		}),
}));

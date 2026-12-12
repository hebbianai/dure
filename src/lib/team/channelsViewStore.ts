// The Channels view's presentation state in this window: which
// organization and conversation it shows, which side panel is open, and
// whether the new-channel field is open. It says what the view shows; it
// reads, acknowledges and changes nothing.
import { create } from "zustand";
import type { ConversationKey, OrganizationId } from "@/lib/team/teamModel";

export type ChannelsPanel =
	| { kind: "thread"; root: number }
	| { kind: "members" }
	| null;

interface ChannelsViewState {
	organization: OrganizationId | null;
	/** The conversation last shown in each organization, keyed by the
	 * host's ids, so a Map. */
	conversations: ReadonlyMap<OrganizationId, ConversationKey>;
	panel: ChannelsPanel;
	/** The new-channel field is open in the sidebar. */
	creatingChannel: boolean;
	selectOrganization(organization: OrganizationId): void;
	selectConversation(
		organization: OrganizationId,
		conversation: ConversationKey,
	): void;
	openPanel(panel: ChannelsPanel): void;
	setCreatingChannel(creating: boolean): void;
}

export const useChannelsView = create<ChannelsViewState>((set) => ({
	organization: null,
	conversations: new Map(),
	panel: null,
	creatingChannel: false,
	selectOrganization: (organization) =>
		set({ organization, panel: null, creatingChannel: false }),
	selectConversation: (organization, conversation) =>
		set((state) => ({
			organization,
			conversations: new Map(state.conversations).set(organization, conversation),
			panel: null,
		})),
	openPanel: (panel) => set({ panel }),
	setCreatingChannel: (creatingChannel) => set({ creatingChannel }),
}));

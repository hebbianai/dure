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
	/** What the person chose last, until the view shows it: a new channel, a
	 * direct conversation or a workspace just joined is chosen before its
	 * host's news lists it. */
	awaited: OrganizationId | ConversationKey | null;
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
	 * one's place. What the person chose, and is still to be listed, goes
	 * before it. */
	stay(organization: OrganizationId, conversation: ConversationKey | undefined): void;
}

export const useChannelsView = create<ChannelsViewState>((set) => ({
	organization: null,
	conversations: new Map(),
	awaited: null,
	panel: null,
	creatingChannel: null,
	selectOrganization: (organization) =>
		set({ organization, awaited: organization, panel: null, creatingChannel: null }),
	selectConversation: (organization, conversation) =>
		set((state) => ({
			organization,
			conversations: new Map(state.conversations).set(organization, conversation),
			awaited: conversation,
			panel: null,
		})),
	openPanel: (panel) => set({ panel }),
	setCreatingChannel: (creatingChannel) => set({ creatingChannel }),
	stay: (organization, conversation) =>
		set((state) => {
			const held = state.conversations.get(organization);
			const here = state.organization === organization;
			const shown = conversation === undefined || held === conversation;
			// The choice stands until it is there: the workspace itself, or the
			// conversation in the one shown.
			const waits = state.awaited !== null && (here ? state.awaited === held && !shown : true);
			if (waits) return state;
			if (here && shown && state.awaited === null) return state;
			return {
				organization,
				conversations:
					conversation === undefined || shown
						? state.conversations
						: new Map(state.conversations).set(organization, conversation),
				awaited: null,
			};
		}),
}));

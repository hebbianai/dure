// The Channels view's presentation state in this window: which
// organization and conversation it shows, which side panel is open, and
// whether the new-channel field is open. It says what the view shows; it
// reads, acknowledges and changes nothing. What is open says where it was
// opened: the view can go to another workspace or conversation by itself
// (one is gone, or never was chosen), and what was open stays behind.
import { create } from "zustand";
import { type ConversationKey, conversationOf, type OrganizationId } from "@/lib/team/teamModel";

export type ChannelsPanel =
	| { kind: "thread"; conversation: ConversationKey; root: number }
	| { kind: "members"; conversation: ConversationKey }
	| null;

/** What the person chose that the view may not have yet: a new channel, a
 * direct conversation or a workspace just joined is chosen before its
 * host's news lists it. */
export interface ChannelsChoice {
	organization: OrganizationId;
	/** None where the workspace itself was chosen. */
	conversation?: ConversationKey;
}

/** How long a choice waits to be listed. One its host lists later, or
 * never, moves no one: by then they do something else. */
export const CHOICE_WAITS_MS = 30_000;

interface ChannelsViewState {
	/** The workspace on screen. */
	shown: OrganizationId | null;
	/** The conversation on screen in each workspace, or last there. Keyed by
	 * the hosts' ids, so a Map. */
	conversations: ReadonlyMap<OrganizationId, ConversationKey>;
	/** What the person chose last, until the view shows it. What is on
	 * screen stays there meanwhile. */
	awaited: ChannelsChoice | null;
	/** How often the person chose: what they asked for before a choice opens
	 * nothing after it (`unmoved`). */
	choices: number;
	panel: ChannelsPanel;
	/** Where the new-channel field is open in the sidebar. */
	creatingChannel: OrganizationId | null;
	selectOrganization(organization: OrganizationId): void;
	selectConversation(conversation: ConversationKey): void;
	/** `choice` waited long enough. */
	giveUp(choice: ChannelsChoice): void;
	openPanel(panel: ChannelsPanel): void;
	setCreatingChannel(organization: OrganizationId | null): void;
	/** Holds on to what the view shows, also where nobody chose it: a
	 * workspace or a conversation that comes to be listed first takes no
	 * one's place. What was open elsewhere stays behind. */
	stay(organization: OrganizationId, conversation: ConversationKey | undefined): void;
}

export const useChannelsView = create<ChannelsViewState>((set) => {
	const choose = (awaited: ChannelsChoice) => set((state) => ({ awaited, choices: state.choices + 1 }));
	return {
		shown: null,
		conversations: new Map(),
		awaited: null,
		choices: 0,
		panel: null,
		creatingChannel: null,
		selectOrganization: (organization) => choose({ organization }),
		selectConversation: (conversation) =>
			choose({ organization: conversationOf(conversation).organization, conversation }),
		giveUp: (choice) => set((state) => (state.awaited === choice ? { awaited: null } : state)),
		openPanel: (panel) => set({ panel }),
		setCreatingChannel: (creatingChannel) => set({ creatingChannel }),
		stay: (organization, conversation) =>
			set((state) => {
				const { awaited, conversations } = state;
				// A choice is done with once it shows, and let go of with the
				// workspace it was made in, when that is gone.
				const there =
					awaited?.organization === organization &&
					(awaited.conversation === undefined || awaited.conversation === conversation);
				const gone = awaited?.organization === state.shown && state.shown !== organization;
				const next = {
					shown: organization,
					conversations:
						conversation === undefined || conversations.get(organization) === conversation
							? conversations
							: new Map(conversations).set(organization, conversation),
					awaited: there || gone ? null : awaited,
					panel: state.panel?.conversation === conversation ? state.panel : null,
					creatingChannel: state.creatingChannel === organization ? organization : null,
				};
				const same = Object.entries(next).every(([key, value]) => state[key as keyof typeof next] === value);
				return same ? state : next;
			}),
	};
});

/** The choice the view shows now: what the person chose last, once the
 * workspace, and the conversation in it, are listed. None shows what was on
 * screen. */
export function choiceToShow(
	{ awaited }: Pick<ChannelsViewState, "awaited">,
	isListed: (organization: OrganizationId, conversation?: ConversationKey) => boolean,
): ChannelsChoice | undefined {
	return awaited && isListed(awaited.organization, awaited.conversation) ? awaited : undefined;
}

/** Taken when the person asks a host for something: says once it answers
 * whether they are still where they asked, and chose nothing since. Only
 * then does a late answer open anything. */
export function unmoved(): () => boolean {
	const asked = useChannelsView.getState();
	return () => {
		const now = useChannelsView.getState();
		return now.choices === asked.choices && now.shown === asked.shown;
	};
}

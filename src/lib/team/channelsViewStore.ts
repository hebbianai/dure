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

/** A message the person asked to see (#2651): its conversation's timeline
 * brings it on screen and marks it for a moment. Another one each time it
 * is asked, so the same message can be gone to again. */
interface TeamMessageJump {
	readonly conversation: ConversationKey;
	readonly seq: number;
	/** The focus stays where it is: the person is writing. */
	readonly focusStays: boolean;
	readonly id: number;
}

/** What the person chose that the view may not have yet: a new channel, a
 * direct conversation or a workspace just joined is chosen before its
 * host's news lists it. */
export interface ChannelsChoice {
	organization: OrganizationId;
	/** None where the workspace itself was chosen. */
	conversation?: ConversationKey;
}

/** The new-channel field as it was opened once. */
interface NewChannelOpened {
	organization: OrganizationId;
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
	/** How often the person chose, or asked a host for something to open: of
	 * several the last one counts (`unmoved`). */
	choices: number;
	panel: ChannelsPanel;
	/** The message asked for last, until a timeline that holds it shows it. */
	messageJump: TeamMessageJump | null;
	/** Where the new-channel field is open in the sidebar: another one each
	 * time it is opened. */
	creatingChannel: NewChannelOpened | null;
	selectOrganization(organization: OrganizationId): void;
	selectConversation(conversation: ConversationKey): void;
	/** The person asks a host for something to open: what they chose before
	 * and still waits gives way to it. */
	ask(): void;
	openPanel(panel: ChannelsPanel): void;
	/** Asks the timeline of `conversation` for its message `seq`. One that
	 * no timeline holds is let go as a choice is (`CHOICE_WAITS_MS`): it
	 * moves no one later. */
	goToMessage(conversation: ConversationKey, seq: number, how?: { focusStays?: boolean }): void;
	/** The timeline showed the request `id`: it is done with, and not one
	 * made since. */
	clearMessageJump(id: number): void;
	setCreatingChannel(organization: OrganizationId | null): void;
	/** The channel asked for in `field` is made: it closes, and not one
	 * opened since. */
	channelMade(field: NewChannelOpened | null): void;
	/** Holds on to what the view shows, also where nobody chose it: a
	 * workspace or a conversation that comes to be listed first takes no
	 * one's place. What was open elsewhere stays behind. */
	stay(organization: OrganizationId, conversation: ConversationKey | undefined): void;
}

export const useChannelsView = create<ChannelsViewState>((set) => {
	const choose = (choice: ChannelsChoice) => {
		set((state) => {
			// What is on screen already, chosen again: what is open beside it goes.
			const again =
				choice.organization === state.shown &&
				(choice.conversation === undefined || choice.conversation === state.conversations.get(state.shown));
			return { awaited: choice, choices: state.choices + 1, ...(again ? { panel: null } : {}) };
		});
		setTimeout(() => set((state) => (state.awaited === choice ? { awaited: null } : state)), CHOICE_WAITS_MS);
	};
	let nextJumpId = 0;
	return {
		shown: null,
		conversations: new Map(),
		awaited: null,
		choices: 0,
		panel: null,
		messageJump: null,
		creatingChannel: null,
		selectOrganization: (organization) => choose({ organization }),
		selectConversation: (conversation) =>
			choose({ organization: conversationOf(conversation).organization, conversation }),
		ask: () => set((state) => ({ awaited: null, choices: state.choices + 1 })),
		openPanel: (panel) => set({ panel }),
		goToMessage: (conversation, seq, { focusStays = false } = {}) => {
			nextJumpId += 1;
			const jump = { conversation, seq, id: nextJumpId, focusStays };
			set({ messageJump: jump });
			setTimeout(() => set((state) => (state.messageJump === jump ? { messageJump: null } : state)), CHOICE_WAITS_MS);
		},
		clearMessageJump: (id) =>
			set((state) =>
				state.messageJump?.id === id ? { messageJump: null } : state,
			),
		setCreatingChannel: (organization) => set({ creatingChannel: organization === null ? null : { organization } }),
		channelMade: (field) => set((state) => (state.creatingChannel === field ? { creatingChannel: null } : state)),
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
					creatingChannel: state.creatingChannel?.organization === organization ? state.creatingChannel : null,
				};
				const same = Object.entries(next).every(([key, value]) => state[key as keyof typeof next] === value);
				return same ? state : next;
			}),
	};
});

/** The choice the view shows now: what the person chose last, once the
 * workspace, and the conversation in it, are listed. None shows what was on
 * screen. As the app starts nothing was: then its workspace is enough, so
 * that no other is shown, and read, in its place. */
export function choiceToShow(
	{ awaited, shown }: Pick<ChannelsViewState, "awaited" | "shown">,
	isListed: (organization: OrganizationId, conversation?: ConversationKey) => boolean,
): ChannelsChoice | undefined {
	if (!awaited) return undefined;
	const there = isListed(awaited.organization, shown === null ? undefined : awaited.conversation);
	return there ? awaited : undefined;
}

/** Taken when the person asks a host for something to open: says once it
 * answers whether they are still where they asked, and neither chose nor
 * asked for anything since. Only then does the answer open anything. */
export function unmoved(): () => boolean {
	useChannelsView.getState().ask();
	const asked = useChannelsView.getState();
	return () => {
		const now = useChannelsView.getState();
		return now.choices === asked.choices && now.shown === asked.shown;
	};
}

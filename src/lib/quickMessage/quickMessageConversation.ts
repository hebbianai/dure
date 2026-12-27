// The workspace the quick message box (#3098) writes into while one of its
// conversations is chosen: a team client store of its own over the backend's
// client, as Work's screen keeps one while a conversation shows
// (WorkConversationSource). The backend's client holds one watch for all its
// stores and keeps a post it could not send for the client, not the store, so
// a second store neither watches twice nor loses a post when it stops.
import { channelsSnapshot } from "@/lib/team/client/channelsSource";
import type { TeamClient } from "@/lib/team/client/teamClient";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversations } from "@/lib/team/direct/directConversations";
import type { ConversationKey, PrincipalId, TeamChannelsActions, TeamMessage, TeamPrincipal } from "@/lib/team/teamModel";
import { directConversationActions } from "@/lib/work/directConversationSource";
import type { WorkConversationPlace } from "@/lib/work/workConversationStore";

/** How long a Send waits for the conversation to be read before it posts:
 * the post is refused, words kept, if the workspace has not listed it by
 * then. */
const READY_MS = 8_000;

export interface QuickConversations {
	/** The backend's client it was opened over. */
	client: TeamClient;
	viewer: PrincipalId;
	post: TeamChannelsActions["post"];
	/** Waits until the conversation is read, or for `READY_MS` at most. */
	ready(place: WorkConversationPlace): Promise<void>;
	/** The conversation's messages and who wrote them, as read so far. */
	messages(key: ConversationKey): readonly TeamMessage[] | undefined;
	author(principal: string): TeamPrincipal | undefined;
	/** Calls `changed` whenever what it read changed, until the returned
	 * function is called. */
	subscribe(changed: () => void): () => void;
	stop(): void;
}

/** Opens the workspace of the backend `profile`, once the conversations list
 * reached it: nothing before. */
export function openQuickConversations(
	profile: string,
	list: Pick<DirectConversations, "workspaceOf"> = directConversations(),
): QuickConversations | undefined {
	const there = list.workspaceOf(profile);
	if (!there) return undefined;
	const { client, organization } = there;
	const store = createTeamClientStore(client);
	const started = store.start();
	const actions = directConversationActions(store, client, there.files);
	let snapshot: { state: unknown; read: ReturnType<typeof channelsSnapshot> } | undefined;
	const read = () => {
		const state = store.getState();
		if (snapshot?.state !== state) snapshot = { state, read: channelsSnapshot(state, organization, there.files !== undefined) };
		return snapshot.read;
	};
	return {
		client,
		viewer: there.person,
		post: actions.post,
		async ready(place) {
			let bound: ReturnType<typeof setTimeout> | undefined;
			// A read that fails leaves the post to say why: it never throws, or
			// the draft would stay locked.
			const reading = (async () => {
				await started;
				await store.show(place.organization, place.conversation);
			})().catch(() => undefined);
			await Promise.race([reading, new Promise((resolve) => (bound = setTimeout(resolve, READY_MS)))]).finally(() =>
				clearTimeout(bound),
			);
		},
		messages: (key) => read().messages.get(key),
		author: (principal) => read().directory.get(principal),
		subscribe: (changed) => store.subscribe(changed),
		stop: () => store.stop(),
	};
}

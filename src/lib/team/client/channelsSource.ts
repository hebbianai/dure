// The client state as the Channels view reads it (`TeamChannelsSnapshot`),
// and the view's requests as contract commands. The view's components do
// not change between the fixture and the wire: this is where they meet.
import type { TeamClientState, TeamClientStore } from "@/lib/team/client/teamClientStore";
import type { WorkspaceState } from "@/lib/team/client/workspaceState";
import type {
	ConversationId,
	OrganizationId,
	PrincipalId,
	TeamChannelsActions,
	TeamChannelsSnapshot,
	TeamListedConversation,
	TeamMessage,
	TeamPrincipal,
} from "@/lib/team/teamModel";

/** The view shows one organization's viewer: whom this app is there. */
export function channelsSnapshot(
	state: TeamClientState,
	organization: OrganizationId | null,
): TeamChannelsSnapshot {
	// The person's own first, where the hello said which it is.
	const workspaces = [...state.workspaces.values()].sort(
		(a, b) => Number(b.workspace.personal === true) - Number(a.workspace.personal === true),
	);
	const shown = workspaces.find((each) => each.workspace.id === organization) ?? workspaces[0];
	const directory = new Map<PrincipalId, TeamPrincipal>();
	const conversations = new Map<OrganizationId, readonly TeamListedConversation[]>();
	const members = new Map<ConversationId, readonly PrincipalId[]>();
	const messages = new Map<ConversationId, readonly TeamMessage[]>();
	const organizationMembers = new Map<OrganizationId, readonly PrincipalId[]>();
	for (const held of workspaces) {
		for (const [id, person] of held.people) directory.set(id, person);
		organizationMembers.set(held.workspace.id, [...held.people.keys()]);
		conversations.set(
			held.workspace.id,
			[...held.listed.values()].map((listed) => ({
				...listed,
				granted: held.conversationGrants.get(listed.conversation.id) ?? [],
			})),
		);
		for (const [conversation, list] of held.members) members.set(conversation, list);
		for (const [conversation, window] of held.timelines) messages.set(conversation, window.messages);
		for (const [key, window] of held.threads) {
			const [conversation] = key.split("\u0000");
			const byseq = new Map((messages.get(conversation) ?? []).map((message) => [message.seq, message]));
			for (const message of window.messages) byseq.set(message.seq, message);
			messages.set(conversation, [...byseq.values()].sort((a, b) => a.seq - b.seq));
		}
	}
	return {
		viewer: shown?.workspace.principal ?? "",
		organizations: workspaces.map(({ workspace, granted, memoryBroken }: WorkspaceState) => ({
			id: workspace.id,
			name: workspace.name,
			personal: workspace.personal,
			granted,
			...(memoryBroken ? { memoryBroken: { prompt: workspace.prompts === true } } : {}),
		})),
		organizationMembers,
		directory,
		conversations,
		members,
		messages,
		// Milestones are not in the contract at the people-only milestone.
		milestones: new Map(),
	};
}

/** The view's requests, sent through the store as the contract's commands. */
export function channelsActions(store: TeamClientStore): TeamChannelsActions {
	const organizationOf = (conversation: ConversationId) => {
		for (const [organization, held] of store.getState().workspaces) {
			if (held.listed.has(conversation)) return organization;
		}
		return undefined;
	};
	const unknownConversation = { taken: false, notice: { reason: "unknown_conversation" } } as const;
	const inConversation = (
		conversation: ConversationId,
		send: (organization: OrganizationId) => ReturnType<TeamClientStore["send"]>,
	) => {
		const organization = organizationOf(conversation);
		return organization ? send(organization) : Promise.resolve(unknownConversation);
	};
	return {
		show(conversation, threadRoot) {
			const organization = organizationOf(conversation);
			if (organization) void store.show(organization, conversation, threadRoot);
		},
		post: (conversation, draft, threadRoot) =>
			inConversation(conversation, async (organization) => {
				const outcome = await store.send(organization, {
					do: "post",
					conversation,
					...(threadRoot === undefined ? {} : { thread: threadRoot }),
					body: draft.body,
					mentions: draft.mentions,
					clientId: crypto.randomUUID(),
				});
				if (!outcome.taken) return outcome;
				// A post that went out while a limit kept agents from it says so.
				const limited = outcome.notDelivered?.find((each) => each.reason === "member.mentions");
				return limited
					? { taken: true, notice: { reason: limited.reason, untilMs: limited.untilMs } }
					: { taken: true };
			}),
		edit: (conversation, seq, body) =>
			inConversation(conversation, (organization) =>
				store.send(organization, { do: "edit", conversation, seq, body }),
			),
		remove: (conversation, seq) =>
			inConversation(conversation, (organization) =>
				store.send(organization, { do: "delete", conversation, seq }),
			),
		react: (conversation, seq, emoji, on) =>
			inConversation(conversation, (organization) =>
				store.send(organization, { do: "react", conversation, seq, emoji, on }),
			),
		markRead: (conversation, seq) =>
			inConversation(conversation, (organization) => store.markRead(organization, conversation, seq)),
		// Questions and files are not in the contract at the people-only
		// milestone.
		answer: async () => ({ taken: false, notice: { reason: "unsupported" } }),
		readAttachment: async () => {
			throw new Error("team_files_unsupported");
		},
		openAttachment: () => {},
		createChannel: async (organization, channel) => {
			const outcome = await store.send(organization, { do: "create_channel", ...channel });
			return outcome.taken && outcome.conversation
				? { taken: true, conversation: outcome.conversation }
				: { taken: false, notice: outcome.taken ? { reason: "unreadable" } : outcome.notice };
		},
		resetMemory: (organization) => store.resetMemory(organization),
		openDirectMessage: async (organization, principal) => {
			const via = await store.sharedConversation(organization, principal);
			if (!via) return { taken: false, notice: { reason: "not_shared" } };
			const outcome = await store.send(organization, { do: "open_dm", with: principal, via });
			return outcome.taken && outcome.conversation
				? { taken: true, conversation: outcome.conversation }
				: { taken: false, notice: outcome.taken ? { reason: "unreadable" } : outcome.notice };
		},
	};
}

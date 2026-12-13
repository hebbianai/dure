// The client state as the Channels view reads it (`TeamChannelsSnapshot`),
// and the view's requests as contract commands. The view's components do
// not change between the fixture and the wire: this is where they meet.
import { placeNotice } from "@/lib/team/client/placeConflicts";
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
	TeamMissingMessages,
	TeamPrincipal,
	TeamUnsent,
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
	const moreMembers = new Set<ConversationId>();
	const messages = new Map<ConversationId, readonly TeamMessage[]>();
	const missing = new Map<ConversationId, readonly TeamMissingMessages[]>();
	const organizationMembers = new Map<OrganizationId, readonly PrincipalId[]>();
	const unsent = new Map<ConversationId, TeamUnsent[]>();
	for (const held of workspaces) {
		for (const { conversation, seq: _seq, ...change } of held.unsent) {
			unsent.set(conversation, [...(unsent.get(conversation) ?? []), change]);
		}
		for (const [id, person] of held.people) directory.set(id, person);
		// Someone gone is named, and in nothing.
		const isIn = (id: PrincipalId) => {
			const person = held.people.get(id);
			return !(person?.kind === "person" && person.gone);
		};
		organizationMembers.set(held.workspace.id, [...held.people.keys()].filter(isIn));
		conversations.set(
			held.workspace.id,
			[...held.listed.values()].map((listed) => {
				const notice = placeNotice(listed.conversation, held.placeConflicts.get(listed.conversation.id));
				return {
					...listed,
					granted: held.conversationGrants.get(listed.conversation.id) ?? [],
					...(notice ? { placeNotice: notice } : {}),
				};
			}),
		);
		for (const [conversation, list] of held.members) members.set(conversation, list.filter(isIn));
		for (const conversation of held.moreMembers.keys()) moreMembers.add(conversation);
		for (const [conversation, window] of held.timelines) {
			messages.set(conversation, window.messages);
			if (window.missing !== undefined) missing.set(conversation, [{ seq: window.missing }]);
		}
		for (const [key, window] of held.threads) {
			const [conversation, root] = key.split("\u0000");
			const byseq = new Map((messages.get(conversation) ?? []).map((message) => [message.seq, message]));
			for (const message of window.messages) byseq.set(message.seq, message);
			messages.set(conversation, [...byseq.values()].sort((a, b) => a.seq - b.seq));
			if (window.missing !== undefined)
				missing.set(conversation, [...(missing.get(conversation) ?? []), { thread: Number(root), seq: window.missing }]);
		}
	}
	return {
		viewer: shown?.workspace.principal ?? "",
		organizations: workspaces.map(
			({ workspace, people, granted, memoryBroken, membershipConflict, placeConflicts, listed }: WorkspaceState) => {
				const reader = people.get(workspace.principal);
				// Before the log says it, or where the host shows another one:
				// whoever created the workspace.
				const owner = reader ? reader.kind === "person" && reader.role === "owner" : workspace.founded === true;
				const leftOut = [...placeConflicts].some(([id, conflict]) => conflict.now && !listed.has(id));
				return {
					id: workspace.id,
					name: workspace.name,
					personal: workspace.personal,
					granted,
					...(memoryBroken ? { memoryBroken: { prompt: workspace.prompts === true } } : {}),
					...(owner ? { owner: true as const } : {}),
					...(membershipConflict ? { membershipConflict: true as const } : {}),
					...(leftOut ? { leftOut: true as const } : {}),
				};
			},
		),
		organizationMembers,
		directory,
		conversations,
		members,
		moreMembers,
		messages,
		missing,
		// Milestones are not in the contract at the people-only milestone.
		milestones: new Map(),
		unsent,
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
	const unknownMessage = { taken: false, notice: { reason: "unknown_message" } } as const;
	/** Message `seq` of `conversation` as the view shows it: at the top level
	 * or in a thread read. A change names it by its author and client id. */
	const shownMessage = (organization: OrganizationId, conversation: ConversationId, seq: number) => {
		const held = store.getState().workspaces.get(organization);
		if (!held) return undefined;
		// As the view shows them: a thread's copy over the top level's.
		const windows = [
			...[...held.threads].filter(([key]) => key.startsWith(`${conversation}\u0000`)).map(([, window]) => window),
			held.timelines.get(conversation),
		];
		for (const window of windows) {
			const found = window?.messages.find((message) => message.seq === seq);
			if (found) return found;
		}
		return undefined;
	};
	const targetOf = (message: TeamMessage) => ({ author: message.author, clientId: message.clientId });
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
		showMoreMembers: (conversation) =>
			inConversation(conversation, (organization) => store.showMoreMembers(organization, conversation)),
		post: (conversation, draft, threadRoot) =>
			inConversation(conversation, async (organization) => {
				// A reply answers the root the view shows.
				const root = threadRoot === undefined ? undefined : shownMessage(organization, conversation, threadRoot);
				if (threadRoot !== undefined && !root) return unknownMessage;
				const outcome = await store.send(organization, {
					do: "post",
					conversation,
					...(threadRoot === undefined || !root ? {} : { thread: threadRoot, target: targetOf(root) }),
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
		takeDown: (conversation, seq) =>
			inConversation(conversation, async (organization) => {
				const shown = shownMessage(organization, conversation, seq);
				if (!shown) return unknownMessage;
				return store.takeDown(organization, {
					conversation,
					seq,
					...(shown.threadRoot === undefined ? {} : { thread: shown.threadRoot }),
					target: targetOf(shown),
				});
			}),
		edit: (conversation, seq, body) =>
			inConversation(conversation, async (organization) => {
				const shown = shownMessage(organization, conversation, seq);
				if (!shown) return unknownMessage;
				return store.send(organization, {
					do: "edit",
					conversation,
					seq,
					body,
					target: targetOf(shown),
					...(shown.threadRoot === undefined ? {} : { thread: shown.threadRoot }),
				});
			}),
		remove: (conversation, seq) =>
			inConversation(conversation, async (organization) => {
				const shown = shownMessage(organization, conversation, seq);
				if (!shown) return unknownMessage;
				if (await store.sendsKeptEdit(organization, conversation, shown.clientId))
					return { taken: false, notice: { reason: "earlier_not_sent" } };
				return store.send(organization, {
					do: "delete",
					conversation,
					seq,
					target: targetOf(shown),
					...(shown.threadRoot === undefined ? {} : { thread: shown.threadRoot }),
				});
			}),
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
		writeAnyway(conversation) {
			const organization = organizationOf(conversation);
			if (organization) store.writeAnyway(organization, conversation);
		},
		tryAgain: (conversation, message) =>
			inConversation(conversation, (organization) => store.tryAgain(organization, message)),
		tryAllAgain: (organization) => store.tryAllAgain(organization),
		openDirectMessage: async (organization, principal) => {
			const via = await store.sharedConversation(organization, principal);
			if (via === undefined) return { taken: false, notice: { reason: "not_shared" } };
			// A members read was refused: that is why, not that none is shared.
			if (typeof via !== "string") return { taken: false, notice: via.refused };
			const outcome = await store.send(organization, { do: "open_dm", with: principal, via });
			return outcome.taken && outcome.conversation
				? { taken: true, conversation: outcome.conversation }
				: { taken: false, notice: outcome.taken ? { reason: "unreadable" } : outcome.notice };
		},
	};
}

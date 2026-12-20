// The client state as the Channels view reads it (`TeamChannelsSnapshot`),
// and the view's requests as contract commands. The view's components do
// not change between the fixture and the wire: this is where they meet.
import { placeNotice } from "@/lib/team/client/placeConflicts";
import { UNREACHABLE } from "@/lib/team/client/reads";
import type { TeamClient } from "@/lib/team/client/teamClient";
import type { TeamClientState, TeamClientStore } from "@/lib/team/client/teamClientStore";
import type { WorkspaceState } from "@/lib/team/client/workspaceState";
import {
	type ConversationId,
	type ConversationKey,
	conversationKey,
	conversationOf,
	type OrganizationId,
	type PrincipalId,
	type TeamChannelsActions,
	type TeamChannelsSnapshot,
	type TeamListedConversation,
	type TeamMessage,
	type TeamMissingMessages,
	type TeamPrincipal,
	type TeamRefusedChange,
	type TeamUnsent,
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
	const members = new Map<ConversationKey, readonly PrincipalId[]>();
	const moreMembers = new Set<ConversationKey>();
	const messages = new Map<ConversationKey, readonly TeamMessage[]>();
	const missing = new Map<ConversationKey, readonly TeamMissingMessages[]>();
	const organizationMembers = new Map<OrganizationId, readonly PrincipalId[]>();
	const unsent = new Map<ConversationKey, TeamUnsent[]>();
	const refused = new Map<ConversationKey, TeamRefusedChange[]>();
	for (const held of workspaces) {
		// Everything a host gave is put under its workspace here, once.
		const keyOf = (conversation: ConversationId) => conversationKey(held.workspace.id, conversation);
		for (const { conversation, seq: _seq, ...change } of held.unsent) {
			const key = keyOf(conversation);
			unsent.set(key, [...(unsent.get(key) ?? []), change]);
		}
		for (const { conversation, seq: _seq, notSent: _notSent, ...change } of held.refused) {
			const key = keyOf(conversation);
			refused.set(key, [...(refused.get(key) ?? []), change]);
		}
		if (held === shown) for (const [id, person] of held.people) directory.set(id, person);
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
					key: keyOf(listed.conversation.id),
					granted: (held.conversationGrants.get(listed.conversation.id) ?? []).filter(canDo),
					...(notice ? { placeNotice: notice } : {}),
				};
			}),
		);
		for (const [conversation, list] of held.members) members.set(keyOf(conversation), list.filter(isIn));
		for (const conversation of held.moreMembers.keys()) moreMembers.add(keyOf(conversation));
		for (const [conversation, window] of held.timelines) {
			messages.set(keyOf(conversation), window.messages);
			if (window.missing !== undefined) missing.set(keyOf(conversation), [{ seq: window.missing }]);
		}
		for (const [key, window] of held.threads) {
			const [id, root] = key.split("\u0000");
			const conversation = keyOf(id);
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
			({
				workspace,
				people,
				granted,
				memoryBroken,
				membershipConflict,
				placeConflicts,
				unchecked,
				listed,
				restored,
				peopleOutOfDate,
				restoreEnded,
			}: WorkspaceState) => {
				const reader = people.get(workspace.principal);
				// Before the log says it, or where the host shows another one:
				// whoever created the workspace.
				const owner = reader ? reader.kind === "person" && reader.role === "owner" : workspace.founded === true;
				const leftOut = [...placeConflicts].some(([id, conflict]) => conflict.now && !listed.has(id));
				// One a watch brought in since is listed, and shows.
				const notShown = [...unchecked].some((id) => !listed.has(id));
				return {
					id: workspace.id,
					name: workspace.name,
					personal: workspace.personal,
					granted,
					...(memoryBroken ? { memoryBroken: { prompt: workspace.prompts === true } } : {}),
					...(owner ? { owner: true as const } : {}),
					...(membershipConflict ? { membershipConflict: true as const } : {}),
					...(leftOut ? { leftOut: true as const } : {}),
					...(notShown ? { unchecked: true as const } : {}),
					...(restored ? { restored } : {}),
					...(peopleOutOfDate ? { peopleOutOfDate } : {}),
					...(restoreEnded ? { restoreEnded } : {}),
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
		refused,
	};
}

/** A grant this app can make use of. No signature covers a message's files
 * yet, so the host takes none from a person, and the composer offers none. */
const canDo = (action: string) => action !== "file.upload";

/** The view's requests, sent through the store as the contract's commands. */
/** What the view asks of `store`; `client` signs again what a host that went
 * back lost (#1402), which the store holds nothing of. */
export function channelsActions(store: TeamClientStore, client?: TeamClient): TeamChannelsActions {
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
	/** Runs `send` for the conversation `key` names, at its workspace's host:
	 * one no longer listed there is refused. */
	const inConversation = (
		key: ConversationKey,
		send: (
			organization: OrganizationId,
			conversation: ConversationId,
		) => ReturnType<TeamClientStore["send"]>,
	) => {
		const { organization, conversation } = conversationOf(key);
		return store.getState().workspaces.get(organization)?.listed.has(conversation)
			? send(organization, conversation)
			: Promise.resolve(unknownConversation);
	};
	return {
		show(key, threadRoot) {
			const { organization, conversation } = conversationOf(key);
			void store.show(organization, conversation, threadRoot);
		},
		showMoreMembers: (key) =>
			inConversation(key, (organization, conversation) => store.showMoreMembers(organization, conversation)),
		post: (key, draft, threadRoot) =>
			inConversation(key, async (organization, conversation) => {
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
		takeDown: (key, seq) =>
			inConversation(key, async (organization, conversation) => {
				const shown = shownMessage(organization, conversation, seq);
				if (!shown) return unknownMessage;
				return store.takeDown(organization, {
					conversation,
					seq,
					...(shown.threadRoot === undefined ? {} : { thread: shown.threadRoot }),
					target: targetOf(shown),
				});
			}),
		edit: (key, seq, body) =>
			inConversation(key, async (organization, conversation) => {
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
		remove: (key, seq) =>
			inConversation(key, async (organization, conversation) => {
				const shown = shownMessage(organization, conversation, seq);
				if (!shown) return unknownMessage;
				if (await store.sendsKeptEdit(organization, conversation, shown.clientId))
					return { taken: false, notice: { reason: "kept_edit_closed" } };
				return store.send(organization, {
					do: "delete",
					conversation,
					seq,
					target: targetOf(shown),
					...(shown.threadRoot === undefined ? {} : { thread: shown.threadRoot }),
				});
			}),
		react: (key, seq, emoji, on) =>
			inConversation(key, (organization, conversation) =>
				store.send(organization, { do: "react", conversation, seq, emoji, on }),
			),
		markRead: (key, seq) =>
			inConversation(key, (organization, conversation) => store.markRead(organization, conversation, seq)),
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
				? { taken: true, conversation: conversationKey(organization, outcome.conversation) }
				: { taken: false, notice: outcome.taken ? { reason: "unreadable" } : outcome.notice };
		},
		resetMemory: (organization) => store.resetMemory(organization),
		// Who is in, and what is left to tell, is read again after.
		signAgain: async (organization) => {
			let answer: Awaited<ReturnType<TeamClient["signAgain"]>> | undefined;
			try {
				answer = await client?.signAgain(organization);
			} catch {
				answer = undefined;
			}
			void store.refresh(organization);
			if (!answer) return { taken: false, notice: UNREACHABLE.refused };
			if ("refused" in answer) return { taken: false, notice: answer.refused };
			return { taken: true, ...answer };
		},
		writeAnyway(key) {
			const { organization, conversation } = conversationOf(key);
			store.writeAnyway(organization, conversation);
		},
		tryAgain: (key, message) =>
			inConversation(key, (organization) => store.tryAgain(organization, message)),
		tryAllAgain: (organization) => store.tryAllAgain(organization),
		closeRefused: (key, id) => store.closeRefused(conversationOf(key).organization, id),
		addAgents: async (key, agents) => {
			const { organization, conversation } = conversationOf(key);
			if (store.getState().workspaces.get(organization)?.workspace.personal !== true)
				return { taken: false, notice: { reason: "unsupported" } };
			// One at a time, each into the workspace and then the channel: an
			// agent already in either is let in again as it is.
			for (const agent of agents) {
				const registered = await store.send(organization, { do: "register_agent", agent, managers: [] });
				if (!registered.taken) return registered;
				if (registered.principal === undefined) return { taken: false, notice: { reason: "unreadable" } };
				const seated = await store.send(organization, {
					do: "seat_agent",
					conversation,
					agent: registered.principal,
					withManagers: false,
				});
				if (!seated.taken) return seated;
			}
			// Who they are, by name, is read again; the watch tells that they
			// entered the channel.
			void store.refresh(organization);
			return { taken: true };
		},
		openDirectMessage: async (organization, principal) => {
			const via = await store.sharedConversation(organization, principal);
			if (via === undefined) return { taken: false, notice: { reason: "not_shared" } };
			// A members read was refused: that is why, not that none is shared.
			if (typeof via !== "string") return { taken: false, notice: via.refused };
			const outcome = await store.send(organization, { do: "open_dm", with: principal, via });
			return outcome.taken && outcome.conversation
				? { taken: true, conversation: conversationKey(organization, outcome.conversation) }
				: { taken: false, notice: outcome.taken ? { reason: "unreadable" } : outcome.notice };
		},
	};
}

// The client state as the Channels view reads it (`TeamChannelsSnapshot`),
// and the view's requests as contract commands. The view's components do
// not change between the fixture and the wire: this is where they meet.
import { base64ToBytes, bytesToBase64 } from "@/lib/platform/base64";
import type { TeamRefused } from "@/lib/team/client/contract";
import { placeNotice } from "@/lib/team/client/placeConflicts";
import { UNREACHABLE } from "@/lib/team/client/reads";
import type { TeamClient } from "@/lib/team/client/teamClient";
import type { TeamClientState, TeamClientStore } from "@/lib/team/client/teamClientStore";
import { MAX_FILE_BYTES, type WorkspaceFiles } from "@/lib/team/client/workspaceFiles";
import type { WorkspaceState } from "@/lib/team/client/workspaceState";
import { sentAgainAs } from "@/lib/team/deliveryWait";
import {
	type ConversationId,
	type ConversationKey,
	conversationKey,
	conversationOf,
	type OrganizationId,
	type PrincipalId,
	type TeamChannelsActions,
	type TeamChannelsSnapshot,
	type TeamConversationProgress,
	type TeamAttachment,
	type TeamDraftFile,
	type TeamListedConversation,
	type TeamMessage,
	type TeamMissingMessages,
	type TeamPrincipal,
	type TeamRefusedChange,
	type TeamUnsent,
} from "@/lib/team/teamModel";

/** The view shows one organization's viewer: whom this app is there. Files
 * are offered only where `takesFiles`: a personal workspace that keeps them. */
export function channelsSnapshot(
	state: TeamClientState,
	organization: OrganizationId | null,
	takesFiles = false,
): TeamChannelsSnapshot {
	const canDo = (action: string) => takesFiles || action !== "file.upload";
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
	const progress = new Map<ConversationKey, TeamConversationProgress>();
	const earlier = new Set<ConversationKey>();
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
			const key = keyOf(conversation);
			messages.set(key, window.messages);
			if (window.progress) progress.set(key, window.progress);
			if (window.older) earlier.add(key);
			if (window.missing !== undefined) missing.set(key, [{ seq: window.missing }]);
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
		earlier,
		messages,
		progress,
		missing,
		// Milestones are not in the contract at the people-only milestone.
		milestones: new Map(),
		unsent,
		refused,
	};
}

/** A workspace's files, where it keeps them (a personal workspace, #2651):
 * the way they go and come, and how one that came is shown. */
export interface ChannelsFiles {
	files: WorkspaceFiles;
	/** Puts the bytes of a file a message carries in front of the person. */
	show(file: TeamAttachment, bytes: Uint8Array<ArrayBuffer>, target?: "default"): Promise<void>;
}

/** The most files one message carries, as the core counts them. */
const MOST_FILES = 10;

/** The files of a post, each sent before it in the order the person
 * picked them, under names its client id gives, so an upload's own tries
 * are one file. One a message that did not go out carried goes as it is. */
export async function sendPostFiles(
	files: WorkspaceFiles | undefined,
	conversation: ConversationId,
	drafts: readonly TeamDraftFile[],
	clientId: string,
): Promise<readonly TeamAttachment[] | TeamRefused> {
	if (drafts.length === 0) return [];
	if (!files) return { refused: { reason: "files" } };
	if (drafts.length > MOST_FILES) return { refused: { reason: "too_many_attachments" } };
	const sent: TeamAttachment[] = [];
	for (const [at, draft] of drafts.entries()) {
		if (draft.sent) {
			sent.push(draft.sent);
			continue;
		}
		if (draft.dataB64 === undefined) return { refused: { reason: "unknown_attachment" } };
		// Not decoded at all past what a workspace keeps.
		if (draft.bytes > MAX_FILE_BYTES) return { refused: { reason: "invalid_file.too_large" } };
		const one = await files.send(conversation, {
			name: draft.fileName,
			mediaType: draft.mediaType,
			bytes: base64ToBytes(draft.dataB64),
			clientId: `${clientId}-f${at}`,
		});
		if ("refused" in one) return one;
		sent.push(one);
	}
	return sent;
}

/** What the view asks of `store`; `client` signs again what a host that went
 * back lost (#1402), which the store holds nothing of. A team workspace's
 * hosts take no files from a person: no signature covers them yet. */
export function channelsActions(
	store: TeamClientStore,
	client?: TeamClient,
	files?: ChannelsFiles,
): TeamChannelsActions {
	/** One file's bytes at a time: each takes memory for the whole file. */
	let reading: Promise<unknown> = Promise.resolve();
	const streamVideo = files?.files.streamVideo;
	const readFile = async (key: ConversationKey, attachment: TeamAttachment, seq: number) => {
		if (!files) throw new Error("team_files_unsupported");
		const { conversation } = conversationOf(key);
		const read = () => files.files.read({ conversation, seq }, attachment);
		const run = reading.then(read, read);
		reading = run.catch(() => undefined);
		const bytes = await run;
		if ("refused" in bytes) throw new Error(bytes.refused.reason);
		return bytes;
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
			return store.show(organization, conversation, threadRoot).release;
		},
		refreshMessages(key, threadRoot) {
			const { organization, conversation } = conversationOf(key);
			return store.refreshMessages(organization, conversation, threadRoot);
		},
		showMoreMembers: (key) =>
			inConversation(key, (organization, conversation) => store.showMoreMembers(organization, conversation)),
		showEarlier: (key) => {
			const { organization, conversation } = conversationOf(key);
			return store.older(organization, conversation);
		},
		post: (key, draft, threadRoot) =>
			inConversation(key, async (organization, conversation) => {
				// A reply answers the root the view shows.
				const root = threadRoot === undefined ? undefined : shownMessage(organization, conversation, threadRoot);
				if (threadRoot !== undefined && !root) return unknownMessage;
				const clientId = crypto.randomUUID();
				const attachments = await sendPostFiles(files?.files, conversation, draft.files, clientId);
				if ("refused" in attachments) return { taken: false, notice: attachments.refused };
				const outcome = await store.send(organization, {
					do: "post",
					conversation,
					...(threadRoot === undefined || !root ? {} : { thread: threadRoot, target: targetOf(root) }),
					body: draft.body,
					mentions: draft.mentions,
					clientId,
					...(draft.answers === undefined ? {} : { answers: { seq: draft.answers } }),
					...(attachments.length ? { attachments } : {}),
				});
				if (!outcome.taken) return outcome;
				// A post that went out while a limit kept agents from it says so.
				const limited = outcome.notDelivered?.find((each) => each.reason === "member.mentions");
				return limited
					? { taken: true, notice: { reason: limited.reason, untilMs: limited.untilMs } }
					: { taken: true };
			}),
		sendAgain: (key, seq, agent) =>
			inConversation(key, async (organization, conversation) => {
				const shown = shownMessage(organization, conversation, seq);
				if (!shown) return unknownMessage;
				const { threadRoot, attachments = [], answers } = shown;
				const root = threadRoot === undefined ? undefined : shownMessage(organization, conversation, threadRoot);
				if (threadRoot !== undefined && !root) return unknownMessage;
				const clientId = sentAgainAs(shown, agent);
				// A file belongs to the one message it went with.
				const drafts: TeamDraftFile[] = [];
				try {
					for (const file of attachments) {
						const bytes = await readFile(key, file, seq);
						drafts.push({ fileName: file.name, mediaType: file.mediaType, bytes: file.bytes, dataB64: bytesToBase64(bytes) });
					}
				} catch {
					return { taken: false, notice: { reason: "unknown_attachment" } };
				}
				const sent = await sendPostFiles(files?.files, conversation, drafts, clientId);
				if ("refused" in sent) return { taken: false, notice: sent.refused };
				return store.send(organization, {
					do: "post",
					conversation,
					...(threadRoot === undefined || !root ? {} : { thread: threadRoot, target: targetOf(root) }),
					body: shown.body,
					// Whoever else it named has it.
					mentions: shown.mentions.filter((mention) => mention === agent),
					clientId,
					...(answers === undefined ? {} : { answers: { seq: answers.seq } }),
					...(sent.length ? { attachments: sent } : {}),
				});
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
		// An answer is one of the person's messages with no words of its own:
		// the host writes them from what was chosen or filled in (#2651).
		answer: (key, seq, value) =>
			inConversation(key, async (organization, conversation) => {
				const outcome = await store.send(organization, {
					do: "post",
					conversation,
					body: "",
					mentions: [],
					clientId: crypto.randomUUID(),
					answers: { seq, value },
				});
				return outcome.taken ? { taken: true } : outcome;
			}),
		readAttachment: async (key, attachment, seq) => ({
			mime: attachment.mediaType,
			dataB64: bytesToBase64(await readFile(key, attachment, seq)),
		}),
		readAttachmentHead: async (key, attachment, seq, limit) => {
			if (!files) throw new Error("team_files_unsupported");
			const head = await files.files.head({ conversation: conversationOf(key).conversation, seq }, attachment, limit);
			if ("refused" in head) throw new Error(head.refused.reason);
			return head;
		},
		streamVideo: streamVideo && ((key, attachment, seq) =>
			streamVideo(conversationOf(key).conversation, attachment, seq)),
		openAttachment: async (key, attachment, seq, target) => {
			if (!files) throw new Error("team_files_unsupported");
			const bytes = await readFile(key, attachment, seq);
			if (target) await files.show(attachment, bytes, target);
			else await files.show(attachment, bytes);
		},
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

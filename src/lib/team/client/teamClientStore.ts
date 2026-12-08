// The Channels view's client state over one TeamClient: it reads each
// joined workspace, keeps it current from the host's watch, and reads again
// whatever a watch gap may have left behind. It sequences requests only;
// every change to what it holds is a pure function in `workspaceState.ts`.
// It holds no React: a component subscribes to it.
import {
	readAnswer,
	readReply,
	type TeamAnswer,
	type TeamCommand,
	type TeamQuery,
	type TeamRefused,
} from "@/lib/team/client/contract";
import type { TeamClient } from "@/lib/team/client/teamClient";
import {
	applyWatched,
	emptyWorkspace,
	threadKey,
	withAnswer,
	withReadMark,
	type WorkspaceState,
} from "@/lib/team/client/workspaceState";
import type {
	ConversationId,
	OrganizationId,
	TeamNotDelivered,
	TeamOutcome,
} from "@/lib/team/teamModel";

/** How many messages one read asks for. */
const PAGE = 50;
/** How many conversations one list page asks for. */
const LIST_PAGE = 100;

export interface TeamClientState {
	/** Joined workspaces in the order the device lists them. */
	workspaces: ReadonlyMap<OrganizationId, WorkspaceState>;
}

const UNREACHABLE: TeamRefused = { refused: { reason: "unavailable" } };

export function createTeamClientStore(client: TeamClient) {
	let state: TeamClientState = { workspaces: new Map() };
	const listeners = new Set<() => void>();
	const stops = new Map<OrganizationId, () => void>();
	/** What the view shows, read again after a watch gap. */
	const shown = new Map<OrganizationId, { conversations: Set<ConversationId>; threads: Set<string> }>();

	const set = (next: TeamClientState) => {
		state = next;
		for (const listener of listeners) listener();
	};
	const update = (organization: OrganizationId, change: (held: WorkspaceState) => WorkspaceState) => {
		const held = state.workspaces.get(organization);
		if (!held) return;
		set({ workspaces: new Map(state.workspaces).set(organization, change(held)) });
	};
	const shownIn = (organization: OrganizationId) => {
		let entry = shown.get(organization);
		if (!entry) {
			entry = { conversations: new Set(), threads: new Set() };
			shown.set(organization, entry);
		}
		return entry;
	};

	/** A query's answer, with an unreachable host read as a refusal. */
	const ask = async (organization: OrganizationId, query: TeamQuery): Promise<TeamAnswer | TeamRefused> => {
		try {
			return readAnswer(await client.query(organization, query));
		} catch {
			return UNREACHABLE;
		}
	};
	const read = async (
		organization: OrganizationId,
		query: TeamQuery,
		asked: Parameters<typeof withAnswer>[2],
	) => {
		const answer = await ask(organization, query);
		if (!("refused" in answer)) update(organization, (held) => withAnswer(held, answer, asked));
		return answer;
	};

	const readConversations = async (organization: OrganizationId) => {
		let after: ConversationId | undefined;
		let replace = true;
		do {
			const answer = await read(
				organization,
				{ read: "conversations", ...(after ? { after } : {}), limit: LIST_PAGE },
				{ read: "conversations", replace },
			);
			replace = false;
			after = !("refused" in answer) && answer.answer === "conversations" ? answer.next : undefined;
		} while (after);
	};
	const readGrants = (organization: OrganizationId, conversation: ConversationId) =>
		read(
			organization,
			{
				read: "granted",
				resource: { scope: { in: "organization", id: organization }, kind: "conversation", id: conversation },
			},
			{ read: "granted", conversation },
		);
	const readTimeline = (organization: OrganizationId, conversation: ConversationId) =>
		read(
			organization,
			{ read: "timeline", conversation, range: "latest", limit: PAGE },
			{ read: "timeline", conversation, range: "latest" },
		);
	const readThread = (organization: OrganizationId, conversation: ConversationId, root: number) =>
		read(
			organization,
			{ read: "thread", conversation, root, range: "latest", limit: PAGE },
			{ read: "thread", conversation, root, range: "latest" },
		);

	/** Everything the workspace shows, read from the start: on joining it,
	 * and after a watch gap. */
	const readAll = async (organization: OrganizationId) => {
		await Promise.all([
			readConversations(organization),
			read(organization, { read: "people" }, { read: "people" }),
			read(
				organization,
				{
					read: "granted",
					resource: { scope: { in: "organization", id: organization }, kind: "organization", id: organization },
				},
				{ read: "granted" },
			),
		]);
		const held = state.workspaces.get(organization);
		const view = shownIn(organization);
		await Promise.all([
			...[...(held?.listed.keys() ?? [])].map((conversation) => readGrants(organization, conversation)),
			...[...view.conversations].map((conversation) => readTimeline(organization, conversation)),
			...[...view.threads].map((key) => {
				const [conversation, root] = key.split("\u0000");
				return readThread(organization, conversation, Number(root));
			}),
		]);
	};

	const watch = (organization: OrganizationId) => {
		const stop = client.watch(organization, 0, (document) => {
			const answer = readAnswer(document);
			if ("refused" in answer || answer.answer !== "watched") return;
			const before = state.workspaces.get(organization)?.stale ?? false;
			update(organization, (held) => applyWatched(held, answer.watched));
			if (!before && state.workspaces.get(organization)?.stale) {
				void readAll(organization).then(() => update(organization, (held) => ({ ...held, stale: false })));
			}
		});
		stops.set(organization, stop);
	};

	/** A command's outcome, as the view takes it. */
	const send = async (
		organization: OrganizationId,
		command: TeamCommand,
	): Promise<TeamOutcome<{ conversation?: ConversationId; notDelivered?: readonly TeamNotDelivered[] }>> => {
		let document: unknown;
		try {
			document = await client.command(organization, command);
		} catch {
			return { taken: false, notice: UNREACHABLE.refused };
		}
		const reply = readReply(document);
		if ("refused" in reply) return { taken: false, notice: reply.refused };
		if (command.do === "mark_read") {
			update(organization, (held) => withReadMark(held, command.conversation, command.seq));
		}
		if (reply.reply === "conversation") return { taken: true, conversation: reply.id };
		if (reply.reply === "posted") return { taken: true, notDelivered: reply.notDelivered };
		return { taken: true };
	};

	return {
		getState: () => state,
		subscribe(listener: () => void) {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		/** Reads every joined workspace and starts watching each. */
		async start() {
			let joined: Awaited<ReturnType<TeamClient["workspaces"]>>;
			try {
				joined = await client.workspaces();
			} catch {
				return;
			}
			set({ workspaces: new Map(joined.map((workspace) => [workspace.id, emptyWorkspace(workspace)])) });
			for (const workspace of joined) watch(workspace.id);
			await Promise.all(joined.map((workspace) => readAll(workspace.id)));
		},
		stop() {
			for (const stop of stops.values()) stop();
			stops.clear();
		},
		/** The view shows this conversation, or one of its threads: read it if
		 * it has not been, and keep it current from then on. */
		async show(organization: OrganizationId, conversation: ConversationId, root?: number) {
			const view = shownIn(organization);
			const held = state.workspaces.get(organization);
			if (root === undefined) {
				view.conversations.add(conversation);
				const reads: Promise<unknown>[] = [];
				if (!held?.timelines.has(conversation)) reads.push(readTimeline(organization, conversation));
				if (!held?.members.has(conversation))
					reads.push(read(organization, { read: "members", conversation }, { read: "members", conversation }));
				if (!held?.conversationGrants.has(conversation)) reads.push(readGrants(organization, conversation));
				await Promise.all(reads);
			} else {
				view.threads.add(threadKey(conversation, root));
				if (!held?.threads.has(threadKey(conversation, root))) await readThread(organization, conversation, root);
			}
		},
		/** A conversation both the person and `principal` read, for opening
		 * a direct conversation (`open_dm` names one): the members already
		 * read, else those of each channel in turn. */
		async sharedConversation(organization: OrganizationId, principal: string) {
			const held = () => state.workspaces.get(organization);
			const shares = (conversation: ConversationId) =>
				held()?.members.get(conversation)?.includes(principal) ?? false;
			const known = [...(held()?.members.keys() ?? [])].find(shares);
			if (known) return known;
			for (const conversation of held()?.listed.keys() ?? []) {
				if (held()?.members.has(conversation)) continue;
				await read(organization, { read: "members", conversation }, { read: "members", conversation });
				if (shares(conversation)) return conversation;
			}
			return undefined;
		},
		/** Reads the messages before the oldest one held. */
		async older(organization: OrganizationId, conversation: ConversationId) {
			const oldest = state.workspaces.get(organization)?.timelines.get(conversation)?.messages[0];
			if (!oldest) return;
			const range = { before: oldest.seq };
			await read(
				organization,
				{ read: "timeline", conversation, range, limit: PAGE },
				{ read: "timeline", conversation, range },
			);
		},
		send,
	};
}

export type TeamClientStore = ReturnType<typeof createTeamClientStore>;

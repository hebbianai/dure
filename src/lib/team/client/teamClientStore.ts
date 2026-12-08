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
	followUps,
	replayEvents,
	threadKey,
	withAnswer,
	withReadMark,
	type WorkspaceState,
} from "@/lib/team/client/workspaceState";
import type { TeamEvent } from "@/lib/team/client/contract";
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
/** How many recent events are kept to replay after a read: the core's own
 * bound on how far behind a watcher may be (`watch::MAX_BEHIND`). */
const RECENT = 1_000;

/** What the store keeps of one workspace's watch besides its state. */
interface Watching {
	stop: () => void;
	/** Events lately applied, by log entry, to replay over a read's answer. */
	recent: { seq: number; event: TeamEvent }[];
	/** Counts the log's beginnings: a read asked before the latest gap has
	 * nothing to replay over it. */
	epoch: number;
	/** Roots whose reply count to read again, and whether the list is due. */
	due: { roots: Map<string, { conversation: ConversationId; seq: number }>; list: boolean };
	flushing: boolean;
	/** A re-read after a gap is under way. */
	rereading: boolean;
}

/** How long to wait before reading again after a host that could not be
 * reached, doubling up to the longest. */
const RETRY_MS = 1_000;
const MAX_RETRY_MS = 30_000;

export interface TeamClientState {
	/** Joined workspaces in the order the device lists them. */
	workspaces: ReadonlyMap<OrganizationId, WorkspaceState>;
}

const UNREACHABLE: TeamRefused = { refused: { reason: "unavailable" } };

export function createTeamClientStore(client: TeamClient, options: { retryMs?: number } = {}) {
	const retryMs = options.retryMs ?? RETRY_MS;
	let state: TeamClientState = { workspaces: new Map() };
	const listeners = new Set<() => void>();
	const watching = new Map<OrganizationId, Watching>();
	/** Counts starts and stops, so an answer to an older start does nothing. */
	let generation = 0;
	/** What the view shows, read again after a watch gap. */
	const shown = new Map<OrganizationId, { conversations: Set<ConversationId>; threads: Set<string> }>();

	const stopWatching = () => {
		for (const watch of watching.values()) watch.stop();
		watching.clear();
	};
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
	/** A read: its answer applied, then every event that came while it was
	 * asked for applied again over it, so whichever of the two came first
	 * they agree (each event applies the same however often it does). */
	const read = async (
		organization: OrganizationId,
		query: TeamQuery,
		asked: Parameters<typeof withAnswer>[2],
	) => {
		const at = state.workspaces.get(organization)?.cursor ?? 0;
		const epoch = watching.get(organization)?.epoch;
		const answer = await ask(organization, query);
		if (!("refused" in answer)) {
			const watch = watching.get(organization);
			// After a gap the log's numbers began again: the re-read that the
			// gap started follows this one.
			const since = watch && watch.epoch === epoch ? watch.recent.filter((entry) => entry.seq > at) : [];
			let due: ReturnType<typeof followUps> | undefined;
			update(organization, (held) => {
				const answered = withAnswer(held, answer, asked);
				due = followUps(answered, since);
				return replayEvents(answered, since);
			});
			if (due) enqueue(organization, due);
		}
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
	 * and after a watch gap. False when the host could not be reached for
	 * some of it. */
	const readAll = async (organization: OrganizationId): Promise<boolean> => {
		const first = await Promise.all([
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
		const second = await Promise.all([
			...[...(held?.listed.keys() ?? [])].map((conversation) => readGrants(organization, conversation)),
			...[...(held?.members.keys() ?? [])].map((conversation) =>
				read(organization, { read: "members", conversation }, { read: "members", conversation }),
			),
			...[...view.conversations].map((conversation) => readTimeline(organization, conversation)),
			...[...view.threads].map((key) => {
				const [conversation, root] = key.split("\u0000");
				return readThread(organization, conversation, Number(root));
			}),
		]);
		const unreachable = (answer: unknown) =>
			typeof answer === "object" && answer !== null && "refused" in answer &&
			(answer as TeamRefused).refused.reason === UNREACHABLE.refused.reason;
		return ![...first, ...second].some(unreachable);
	};

	/** Reads everything again after a gap until one whole read finishes with
	 * the host reached and no new gap meanwhile; only then is the workspace
	 * current again. */
	const reread = async (organization: OrganizationId, watch: Watching, mine: number) => {
		if (watch.rereading) return;
		watch.rereading = true;
		let wait = retryMs;
		try {
			for (;;) {
				const epoch = watch.epoch;
				const reached = await readAll(organization);
				if (mine !== generation) return;
				if (reached && epoch === watch.epoch) {
					update(organization, (current) => ({ ...current, stale: false }));
					return;
				}
				if (!reached) {
					await new Promise((resume) => setTimeout(resume, wait));
					wait = Math.min(wait * 2, MAX_RETRY_MS);
				}
			}
		} finally {
			watch.rereading = false;
		}
	};

	/** Notes the reads a batch of events left due, and asks for them. */
	const enqueue = (organization: OrganizationId, due: ReturnType<typeof followUps>) => {
		const watch = watching.get(organization);
		if (!watch || (!due.conversations && due.roots.length === 0)) return;
		watch.due.list ||= due.conversations;
		for (const root of due.roots) watch.due.roots.set(threadKey(root.conversation, root.seq), root);
		flush(organization, watch);
	};

	/** The reads a batch of events left due, once the batch is applied. */
	const flush = (organization: OrganizationId, watch: Watching) => {
		if (watch.flushing) return;
		watch.flushing = true;
		queueMicrotask(() => {
			watch.flushing = false;
			const { roots, list } = watch.due;
			watch.due = { roots: new Map(), list: false };
			if (list) void readConversations(organization);
			for (const { conversation, seq } of roots.values()) {
				void read(
					organization,
					{ read: "timeline", conversation, range: { after: seq - 1 }, limit: 1 },
					{ read: "refresh", conversation },
				);
			}
		});
	};

	const watch = (organization: OrganizationId, mine: number) => {
		const watch: Watching = {
			stop: () => {},
			recent: [],
			epoch: 0,
			due: { roots: new Map(), list: false },
			flushing: false,
			rereading: false,
		};
		watching.set(organization, watch);
		watch.stop = client.watch(organization, 0, (document) => {
			if (mine !== generation) return;
			const answer = readAnswer(document);
			if ("refused" in answer || answer.answer !== "watched") return;
			const { watched } = answer;
			if (watched.gap) {
				watch.epoch += 1;
				watch.recent = [];
			}
			watch.recent = [...watch.recent, ...watched.events].slice(-RECENT);
			const before = state.workspaces.get(organization);
			update(organization, (held) => applyWatched(held, watched));
			// What is due is judged against what was held before the batch:
			// a conversation the list did not know yet, a root it holds.
			if (before) enqueue(organization, followUps(before, watched.events));
			if (watched.gap) void reread(organization, watch, mine);
		});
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
			stopWatching();
			const mine = ++generation;
			let joined: Awaited<ReturnType<TeamClient["workspaces"]>>;
			try {
				joined = await client.workspaces();
			} catch {
				return;
			}
			// Stopped, or started again, while the list was on its way.
			if (mine !== generation) return;
			set({ workspaces: new Map(joined.map((workspace) => [workspace.id, emptyWorkspace(workspace)])) });
			for (const workspace of joined) watch(workspace.id, mine);
			await Promise.all(joined.map((workspace) => readAll(workspace.id)));
		},
		stop() {
			generation += 1;
			stopWatching();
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

// The person's conversations with their agents, as one list over this
// computer's backend and their servers' (#2825). Each backend keeps its own
// agents' conversations; this reads the newest of each, keeps them current
// while a window shows the list, and holds no copy of its own beyond it.
//
// Nothing here runs on a timer while a backend is there: one watch is held
// for each, and only while the list shows in a window somebody sees. One that
// can't be reached, is from before it kept what its agents say, or has nothing
// from them yet, is asked again with growing pauses.
import { backendFeedRetryDelayMs } from "@/lib/agents/backendProfileFeedWatch";
import type { OpenedConversation, WorkspaceStatus } from "@/lib/ipc/backendWorkspace";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import type { TeamRefused } from "@/lib/team/client/contract";
import type { KeptPost, KeptPosts } from "@/lib/team/client/keptPosts";
import { spread } from "@/lib/team/client/pacing";
import {
	createPersonalTeamClient,
	type KnownAgent,
	type PersonalCalls,
	type PersonalWorkspaceFacts,
} from "@/lib/team/client/personalTeamClient";
import { documentVisibility, type PageVisibility } from "@/lib/team/client/readMarks";
import { notServed } from "@/lib/team/client/reads";
import type { TeamRecentPlace } from "@/lib/team/client/recentContract";
import type { TeamClient } from "@/lib/team/client/teamClient";
import type { TeamRecentConversation } from "@/lib/team/teamModel";

/** The most conversations one page asks for. */
const PAGE = 50;
/** The most conversations of one backend the list holds. A server may go on
 * naming new ones for as long as it is asked. */
const MOST = 1_000;
/** The least time from one watch of a backend to the next. */
const PACE_MS = 1_000;
/** The longest until a backend that has nothing from its agents yet is asked
 * again: their first message shows no later than this. */
const FIRST_MESSAGE_MS = 10_000;

/** A backend whose conversations are in the list. */
export interface DirectSource {
	/** Its backend profile here. */
	profile: string;
	/** What the person calls the server it runs on; absent for this computer. */
	server?: string;
}

/** `ready`: read, also when it has nothing from its agents yet.
 * `old`: from before it kept what its agents say, until it is updated.
 * `unreachable`: what was read of it before stays in the list. */
type DirectSourceState = "reading" | "ready" | "unreachable" | "old";

export interface DirectConversation extends TeamRecentConversation {
	/** Names it among all backends': two may name theirs alike. */
	key: string;
	source: DirectSource;
	/** An answer of the person's in it did not go out. */
	notSent: boolean;
}

export interface DirectConversationsState {
	/** Newest message first. */
	rows: readonly DirectConversation[];
	/** The unread messages and the open questions in what was read. */
	unread: number;
	asking: number;
	sources: readonly (DirectSource & { state: DirectSourceState })[];
	/** Older ones can be read. */
	more: boolean;
}

/** A backend's workspace, with the client that reads and writes there. */
interface DirectWorkspace extends PersonalWorkspaceFacts {
	client: TeamClient;
}

export interface DirectConversationsOptions {
	status(profile: string): Promise<WorkspaceStatus>;
	calls(profile: string, person: string): PersonalCalls;
	/** Opens the person's conversation with one of that backend's agents. */
	openWith(profile: string, agentId: string): Promise<OpenedConversation | TeamRefused>;
	/** Where the person's answers to that backend's agents are kept until it
	 * answers. */
	kept(profile: string): KeptPosts;
	/** What the person is called. */
	personName: string;
	/** A server has conversations with the person, which are in the list now. */
	shown(profile: string): void;
	/** Whether the window is seen: nothing is asked while nobody sees it. */
	visibility?: PageVisibility;
}

/** One backend's conversations. */
function createBackendList(profile: string, options: DirectConversationsOptions, changed: () => void) {
	let state: DirectSourceState = "reading";
	let workspace: DirectWorkspace | undefined;
	let rows: readonly TeamRecentConversation[] = [];
	let next: TeamRecentPlace | undefined;
	let failures = 0;
	/** What runs while the list shows; another each time it shows again. */
	let run:
		| {
				timer?: ReturnType<typeof setTimeout>;
				unwatch?: () => void;
				/** The reads of the list, one after another. */
				turn: Promise<void>;
				/** How often its status was asked: only the last word counts. */
				asked: number;
		  }
		| undefined;

	const become = (to: DirectSourceState) => {
		state = to;
		changed();
	};
	const agents = (): KnownAgent[] =>
		rows.flatMap((row) =>
			row.with.flatMap(({ kind, agentId, name, principal }) =>
				kind === "agent" && agentId !== undefined ? [{ id: agentId, name: name ?? agentId, principal }] : [],
			),
		);

	const hasMore = () => next !== undefined && rows.length < MOST;

	/** Starts again from the backend's status after a while. */
	const retry = (as: DirectSourceState, longestMs = Number.POSITIVE_INFINITY) => {
		const mine = run;
		if (!mine) return;
		mine.unwatch?.();
		mine.unwatch = undefined;
		clearTimeout(mine.timer);
		mine.timer = setTimeout(() => void open(), Math.min(spread(backendFeedRetryDelayMs(failures)), longestMs));
		failures += 1;
		become(as);
	};
	/** The client of the workspace the backend says it has. */
	const enter = ({ organization, person }: PersonalWorkspaceFacts): DirectWorkspace => {
		if (workspace?.organization === organization && workspace.person === person) return workspace;
		// Another workspace than before: nothing read of that one is in it.
		rows = [];
		next = undefined;
		const client = createPersonalTeamClient({ organization, person }, options.calls(profile, person), {
			known: agents,
			personName: options.personName,
			kept: options.kept(profile),
			paceMs: PACE_MS,
			onAway: () => retry("unreachable"),
		});
		workspace = { organization, person, client };
		return workspace;
	};
	const open = async () => {
		const mine = run;
		if (!mine) return;
		clearTimeout(mine.timer);
		mine.asked += 1;
		const turn = mine.asked;
		const word = await options.status(profile);
		if (mine !== run || turn !== mine.asked) return;
		if (word.says === "empty") {
			workspace = undefined;
			rows = [];
			next = undefined;
			return retry("ready", FIRST_MESSAGE_MS);
		}
		if (word.says !== "open") return retry(word.says);
		const { client, organization } = enter(word.workspace);
		// It starts with a gap, so the list is read at once. It is held again
		// once that is done: a connection serves one request at a time.
		mine.unwatch = client.watch(organization, () => read());
	};
	const ask = async (after?: TeamRecentPlace) => {
		const mine = run;
		const asked = workspace;
		if (!mine || !asked) return undefined;
		const { client, organization } = asked;
		const answer = await client.query(organization, {
			read: "recent",
			kinds: ["dm"],
			...(after ? { after } : {}),
			limit: PAGE,
		});
		// What a workspace says that is not this backend's any more is not for
		// this list.
		if (mine !== run || asked !== workspace) return undefined;
		if ("answer" in answer && answer.answer === "recent") return answer;
		retry(notServed(answer) ? "old" : "unreachable");
		return undefined;
	};
	/** `row` with the earliest time its newest message was told with: one from
	 * a clock that runs ahead is cut to now at each read, and would never
	 * grow older. */
	const asFirstSeen = (row: TeamRecentConversation): TeamRecentConversation => {
		const before = rows.find((each) => each.conversation === row.conversation)?.newest;
		if (before?.seq !== row.newest.seq || before.atMs >= row.newest.atMs) return row;
		return { ...row, newest: { ...row.newest, atMs: before.atMs } };
	};
	/** Reads the newest page. */
	const read = async () => {
		const mine = run;
		if (!mine) return;
		mine.turn = mine.turn.then(async () => {
			const page = await ask();
			if (!page) return;
			const items = page.items.map(asFirstSeen);
			const end = page.next;
			const inPage = new Set(items.map((item) => item.conversation));
			// What changed stands above what did not. So beyond a page with a
			// conversation that is as it was, what was read before still stands;
			// beyond any other there may be more that is new.
			const newest = new Map(rows.map((row) => [row.conversation, row.newest.seq]));
			const joins = items.some((item) => newest.get(item.conversation) === item.newest.seq);
			const older =
				end && joins ? rows.filter((row) => row.newest.atMs <= end.atMs && !inPage.has(row.conversation)) : [];
			if (older.length === 0) next = end;
			rows = [...items, ...older].slice(0, MOST);
			failures = 0;
			if (rows.length > 0) options.shown(profile);
			become("ready");
		});
		await mine.turn;
	};
	return {
		start() {
			run = { turn: Promise.resolve(), asked: 0 };
			if (state !== "ready") become("reading");
			void open();
		},
		stop() {
			run?.unwatch?.();
			clearTimeout(run?.timer);
			run = undefined;
			failures = 0;
		},
		/** Reads the page after the last one, when there is one. */
		async more() {
			const mine = run;
			if (!mine || !hasMore()) return;
			mine.turn = mine.turn.then(async () => {
				const page = hasMore() && (await ask(next));
				if (!page) return;
				const held = new Set(rows.map((row) => row.conversation));
				rows = [...rows, ...page.items.filter((item) => !held.has(item.conversation))].slice(0, MOST);
				next = page.next;
				changed();
			});
			await mine.turn;
		},
		read: () => ({ state, rows, more: state === "ready" && hasMore() }),
		workspace: () => workspace,
		/** Asks for the workspace now, when there was none: the backend makes it
		 * with the first conversation. */
		async reach() {
			if (workspace) return;
			if (run) return open();
			const word = await options.status(profile);
			if (word.says === "open") enter(word.workspace);
		},
	};
}

export type DirectConversations = ReturnType<typeof createDirectConversations>;

export function createDirectConversations(options: DirectConversationsOptions) {
	const listeners = new Set<() => void>();
	const lists = new Map<string, { source: DirectSource; list: ReturnType<typeof createBackendList> }>();
	const told = new Set<string>();
	const visibility = options.visibility ?? documentVisibility;
	/** How many lists show, and what runs for them while the window is seen. */
	let showing = 0;
	let running = false;
	let stopSeeing = () => {};
	let state: DirectConversationsState = { rows: [], unread: 0, asking: 0, sources: [], more: false };

	const changed = () => {
		const held = [...lists.values()].map(({ source, list }) => ({ source, ...list.read() }));
		const rows = held.flatMap(({ source, rows: own }) => {
			const notSent = new Set(
				options
					.kept(source.profile)
					.list()
					.flatMap((post) => (post.notSent ? [post.conversation] : [])),
			);
			return own.map(
				(row): DirectConversation => ({
					...row,
					key: `${source.profile} ${row.conversation}`,
					source,
					notSent: notSent.has(row.conversation),
				}),
			);
		});
		state = {
			rows: rows.sort((a, b) => b.newest.atMs - a.newest.atMs),
			unread: rows.reduce((all, row) => all + row.unread, 0),
			asking: rows.reduce((all, row) => all + (row.asking ?? 0), 0),
			sources: held.map(({ source, state: is }) => ({ ...source, state: is })),
			more: held.some(({ more }) => more),
		};
		for (const listener of listeners) listener();
	};
	const own: DirectConversationsOptions = {
		...options,
		shown(profile) {
			if (profile === LOCAL_BACKEND_PROFILE || told.has(profile)) return;
			told.add(profile);
			options.shown(profile);
		},
	};

	const follow = () => {
		const run = showing > 0 && visibility.visible();
		if (run === running) return;
		running = run;
		for (const { list } of lists.values()) {
			if (run) list.start();
			else list.stop();
		}
	};

	return {
		getState: () => state,
		subscribe(listener: () => void) {
			listeners.add(listener);
			return () => {
				listeners.delete(listener);
			};
		},
		/** The backends in the list. One that is gone from it goes with what was
		 * read of it. */
		setSources(sources: readonly DirectSource[]) {
			const before = new Map(lists);
			lists.clear();
			for (const source of sources) {
				const held = before.get(source.profile)?.list;
				before.delete(source.profile);
				const list = held ?? createBackendList(source.profile, own, changed);
				lists.set(source.profile, { source, list });
				if (!held && running) list.start();
			}
			for (const [profile, { list }] of before) {
				list.stop();
				told.delete(profile);
			}
			changed();
		},
		/** Keeps the list current until the returned function is called. */
		watch() {
			let over = false;
			showing += 1;
			if (showing === 1) stopSeeing = visibility.onChange(follow);
			follow();
			return () => {
				if (over) return;
				over = true;
				showing -= 1;
				if (showing === 0) stopSeeing();
				follow();
			};
		},
		/** Reads older ones. */
		async more() {
			await Promise.all([...lists.values()].map(({ list }) => list.more()));
		},
		/** The workspace a backend's conversations are in, once it was reached. */
		workspaceOf: (profile: string): DirectWorkspace | undefined => lists.get(profile)?.list.workspace(),
		/** The person's conversation with an agent, for them to write first: the
		 * same one each time, or why there is none. Once it resolves,
		 * `workspaceOf` has its client. */
		async openWith(profile: string, agentId: string): Promise<OpenedConversation | TeamRefused> {
			const opened = await options.openWith(profile, agentId);
			if (!("refused" in opened)) await lists.get(profile)?.list.reach();
			return opened;
		},
		/** Lets go of an answer that did not go out, and gives it back for the
		 * box: its words, and the message it answers. */
		takeBack(profile: string, clientId: string): KeptPost | undefined {
			const kept = options.kept(profile);
			const post = kept.list().find((each) => each.clientId === clientId);
			if (!post) return undefined;
			kept.drop(clientId);
			changed();
			return post;
		},
	};
}

// The person's conversations with their agents, as one list over this
// computer's backend and their servers' (#2825). Each backend keeps its own
// agents' conversations; this reads the newest of each, keeps them current
// while a window shows the list, and holds no copy of its own beyond it.
//
// Nothing here runs on a timer while a backend is there: one watch is held
// for each, and only while the list shows in a window somebody sees. One that
// can't be reached, or is from before it kept what its agents say, is asked
// again with growing pauses, and one that has nothing from them yet with
// steady ones.
import { backendFeedRetryDelayMs } from "@/lib/agents/backendProfileFeedWatch";
import type { OpenedConversation, WorkspaceStatus } from "@/lib/ipc/backendWorkspace";
import { BACKEND_WAIT_MS, type BackendWait } from "@/lib/ipc/dureBackend";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import type { TeamEvent, TeamRefused } from "@/lib/team/client/contract";
import type { KeptPost, KeptPosts } from "@/lib/team/client/keptPosts";
import { MAX_RETRY_MS, spread } from "@/lib/team/client/pacing";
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
import { createWorkspaceFiles, type FileCalls, type WorkspaceFiles } from "@/lib/team/client/workspaceFiles";
import { serverWorkspaceClient } from "@/lib/team/direct/serverWorkspaceClient";
import { createProjectDecisions, type ProjectDecisions } from "@/lib/team/projectDecisions";
import { firstMessageTime, newestIsReaders, recentAgent } from "@/lib/team/recentConversations";
import {
	type ConversationId,
	type ConversationKey,
	conversationKey,
	type SecretSupport,
	type TeamMessage,
	type TeamRecentConversation,
} from "@/lib/team/teamModel";

/** The most conversations one page asks for. */
const PAGE = 50;
/** The most conversations of one backend the list holds. A server may go on
 * naming new ones for as long as it is asked. */
const MOST = 1_000;
/** The least time from one watch of a backend to the next. */
const PACE_MS = 1_000;
/** Allow the status request its full ten-second deadline after a missed call.
 * Keep the probe in flight so a late answer can still clear the warning. */
const STATUS_WAIT_MS = 10_000;
/** How long until a backend that has nothing from its agents yet is asked
 * again. A held watch asks more often than that. */
const FIRST_MESSAGE_MS = 10_000;
/** How long a backend is watched until it counts as one that is there: the
 * next time it breaks off, the pauses begin anew. Longer than it holds a
 * watch, and shorter than a request may take: one that only answers too late
 * is there. */
const STEADY_MS = 8_000;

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
type DirectSourceState = "reading" | "ready" | BackendWait | "old";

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
	/** `notSent`: the person's answers that did not go out and whose
	 * conversation is not among the rows. */
	sources: readonly (DirectSource & { state: DirectSourceState; notSent: readonly KeptPost[]; next?: TeamRecentPlace })[];
	/** Older ones can be read. */
	more: boolean;
}

/** A backend's workspace, with the client that reads and writes there. */
interface DirectWorkspace extends PersonalWorkspaceFacts {
	client: TeamClient;
	directWith?: true;
	/** The way for files; absent while that backend keeps none. */
	files?: WorkspaceFiles;
	/** That backend keeps which message a message answers. */
	answers?: true;
	/** What the person decided there for each project; absent while that
	 * backend keeps none. */
	decisions?: ProjectDecisions;
	/** A value for one command of an agent's can be given there. */
	secrets?: SecretSupport;
	/** One can be kept for a project there and given again. */
	keepsSecrets?: true;
	/** What was said there can be searched. */
	search?: true;
}

/** What a search of one backend's messages (#3270) found, newest first;
 * `part` when it has more conversations than one search covers, or than the
 * list holds. Otherwise why it was not searched: it can't be reached, it is
 * from before it could be, or it is not there yet to ask (`reading`). */
export type DirectSearched =
	| { hits: readonly TeamMessage[]; more: boolean; part?: true }
	| "unreachable"
	| "old"
	| "reading";

export interface DirectConversationsOptions {
	status(profile: string, freshness?: "afterOpen"): Promise<WorkspaceStatus>;
	calls(profile: string, person: string): PersonalCalls & FileCalls;
	/** Opens the person's conversation with one of that backend's agents. */
	openWith(profile: string, agentId: string): Promise<OpenedConversation | TeamRefused>;
	/** Where the person's answers to that backend's agents are kept until it
	 * answers. */
	kept(profile: string): KeptPosts;
	/** Tells each time one of those changed, until the returned function is
	 * called. */
	onKept(listener: () => void): () => void;
	/** Follows changes to this window's backends while the list has readers. */
	followSources?(): () => void;
	/** What the person is called. */
	personName: string;
	/** A server has conversations with the person, which are in the list now. */
	shown(profile: string): void;
	/** Called once when a direct conversation with an agent is first listed on
	 * a backend, after `getState()` includes it and before listeners run. */
	onConversation?(listed: { profile: string; agentId: string; key: ConversationKey }): void;
	/** Whether the window is seen: nothing is asked while nobody sees it. */
	visibility?: PageVisibility;
}

/** Names a conversation among all backends'. */
export const directKey = (profile: string, conversation: string) => `${profile} ${conversation}`;

/** The conversation whose row `event` can change where it stands. A new
 * message moves its conversation to the newest page, which is read anyway,
 * and a row shows no reactions, members or settings. */
function changedInPlace(event: TeamEvent): ConversationId | undefined {
	switch (event.event) {
		case "edited":
		case "deleted":
			return event.message.conversation;
		case "purged":
			return event.conversation;
		default:
			return undefined;
	}
}

/** One backend's conversations. */
function createBackendList(profile: string, options: DirectConversationsOptions, changed: () => void) {
	const visibility = options.visibility ?? documentVisibility;
	let state: DirectSourceState = "reading";
	let workspace: DirectWorkspace | undefined;
	/** The client this list asks itself, and, of a server, the way to tell
	 * the conversation's view that the list holds more. */
	let asks: { client: TeamClient; relist?(): void } | undefined;
	let rows: readonly TeamRecentConversation[] = [];
	let next: TeamRecentPlace | undefined;
	let readStarted = 0;
	let freshRead = 0;
	/** The conversations that changed in place since the list was last read. */
	const changedRows = new Set<ConversationId>();
	let failures = 0;
	/** Since when it is watched without a break. */
	let since: number | undefined;
	/** What runs while the list shows; another each time it shows again. */
	let run:
		| {
				timer?: ReturnType<typeof setTimeout>;
				busy?: ReturnType<typeof setTimeout>;
				silence?: ReturnType<typeof setTimeout>;
				checking?: Promise<void>;
				unwatch?: () => void;
				/** The reads of the list, one after another. */
				turn: Promise<void>;
		  }
		| undefined;

	const become = (to: DirectSourceState) => {
		if (run && to !== "waiting" && to !== "busy") {
			clearTimeout(run.busy);
			run.busy = undefined;
		}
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

	/** Starts again from the backend's status after `pauseMs`, or without it
	 * after a while that grows each time. */
	const retry = (as: DirectSourceState, pauseMs?: number, resume: () => void = open) => {
		const mine = run;
		if (!mine) return;
		mine.unwatch?.();
		mine.unwatch = undefined;
		clearTimeout(mine.timer);
		if (since !== undefined && performance.now() - since >= STEADY_MS) failures = 0;
		const delay = pauseMs ?? spread(backendFeedRetryDelayMs(failures));
		mine.timer = setTimeout(() => {
			mine.timer = undefined;
			if (mine === run) void resume();
		}, as === "waiting" || as === "busy" ? Math.min(delay, MAX_RETRY_MS) : delay);
		failures = pauseMs === undefined ? failures + 1 : 0;
		since = undefined;
		become(as);
	};
	// A failed read and a broken watch share this retry. While the status
	// is pending, the open timeline must not retry the watch on its own.
	const missed = (failure: TeamRefused) => {
		if (!run || run.checking || run.timer || !visibility.visible()) return;
		const { reason } = failure.refused;
		if (notServed(failure) || reason === "hosting.update" || reason === "hosting.server_update") return retry("old");
		run.unwatch?.();
		run.unwatch = undefined;
		if (state !== "busy") become("waiting");
		void open("afterMiss");
	};
	/** The client of the workspace the backend says it has. */
	const enter = ({
		workspace: facts,
		directWith,
		files,
		answers,
		decisions,
		secrets,
		keepsSecrets,
		search,
	}: Extract<WorkspaceStatus, { says: "open" }>): DirectWorkspace => {
		const { organization, person, reads } = facts;
		const calls = options.calls(profile, person);
		const filesNow = files ? createWorkspaceFiles(calls) : undefined;
		const decided = (held?: ProjectDecisions) => (decisions ? (held ?? createProjectDecisions(calls)) : undefined);
		if (workspace?.organization === organization && workspace.person === person && workspace.directWith === directWith && String(workspace.reads) === String(reads)) {
			// One that was updated may keep files since, answers and decisions.
			workspace.files = filesNow;
			workspace.answers = answers;
			workspace.decisions = decided(workspace.decisions);
			workspace.secrets = secrets;
			workspace.keepsSecrets = keepsSecrets;
			workspace.search = search;
			return workspace;
		}
		// A change of identity, lookup support or message features starts a fresh list.
		rows = [];
		next = undefined;
		changedRows.clear();
		heard.clear();
		const personal = createPersonalTeamClient(facts, calls, {
			known: agents,
			knownFromRecent: true,
			personName: options.personName,
			kept: options.kept(profile),
			paceMs: PACE_MS,
			onAway: (failure) => {
				if (workspace?.client === shown.client) missed(failure);
			},
			// The conversation open beside the list holds the same watch: it
			// waits too while nobody sees the window.
			visible: () => visibility.visible() && !run?.timer && !run?.checking,
			onVisible: (seen) => visibility.onChange(seen),
		});
		const shown = serverWorkspaceClient(personal, {
			person,
			local: profile === LOCAL_BACKEND_PROFILE,
			held: () => rows.length,
			indexed: directWith ? { organization, rows: () => workspace?.client === shown.client ? rows : [] } : undefined,
			files: () => workspace?.files !== undefined,
		});
		asks = { client: personal, relist: shown.relist };
		workspace = { ...facts, client: shown.client, directWith, files: filesNow, answers, decisions: decided(), secrets, keepsSecrets, search };
		return workspace;
	};
	function open(reason?: "afterMiss" | "afterOpen"): Promise<void> {
		const mine = run;
		if (!mine) return Promise.resolve();
		if (mine.checking) return mine.checking;
		clearTimeout(mine.timer);
		mine.timer = undefined;
		mine.checking = check(mine, reason);
		return mine.checking;
	}
	async function check(mine: NonNullable<typeof run>, reason?: "afterMiss" | "afterOpen") {
		if (reason === "afterMiss") mine.silence = setTimeout(() => become("unreachable"), STATUS_WAIT_MS);
		const word = await options.status(profile, reason === "afterOpen" ? reason : undefined);
		if (mine !== run) return;
		clearTimeout(mine.silence);
		mine.checking = undefined;
		if (word.says === "empty") {
			workspace = undefined;
			asks = undefined;
			rows = [];
			next = undefined;
			return retry("ready", FIRST_MESSAGE_MS);
		}
		if (word.says !== "open") return retry(word.says);
		const { organization } = enter(word);
		// It starts with a gap, so the list is read at once. It is held again
		// once that is done: a connection serves one request at a time.
		const watch = () => {
			mine.unwatch = asks?.client.watch(organization, ({ gap, events }) => {
				for (const event of events) {
					const conversation = changedInPlace(event);
					if (conversation !== undefined) changedRows.add(conversation);
				}
				return read(gap);
			});
		};
		// Retry returns the list to reading while it joins this check.
		if (reason === "afterMiss" && state !== "reading") {
			mine.busy ??= setTimeout(async () => {
				// A later miss needs its own answer before we can say it is slow.
				const timer = mine.busy;
				if (mine.checking) await mine.checking;
				if (mine === run && timer === mine.busy && state === "waiting") become("busy");
			}, BACKEND_WAIT_MS);
			return retry(state === "busy" ? "busy" : "waiting", undefined, watch);
		}
		if (state === "unreachable" || state === "old") become("reading");
		watch();
	}
	const ask = async (after?: TeamRecentPlace, agentId?: string) => {
		const mine = run;
		const asked = workspace;
		if (!mine || !asked || !asks) return undefined;
		const answer = await asks.client.query(asked.organization, agentId !== undefined
			? { read: "direct_with", agentId }
			: { read: "recent", kinds: ["dm"], ...(after ? { after } : {}), limit: PAGE });
		// What a workspace says that is not this backend's any more is not for
		// this list.
		if (mine !== run || asked !== workspace) return undefined;
		if ("answer" in answer && answer.answer === "recent") return answer;
		missed("refused" in answer ? answer : { refused: { reason: "unreadable" } });
		return undefined;
	};
	const asFirstSeen = (row: TeamRecentConversation) => firstMessageTime(rows, row);
	/** Only an empty page or one DM with exactly the requested agent can
	 * answer the lookup. A broken reply does not establish absence. */
	const readWith = async (agentId: string) => {
		const page = await ask(undefined, agentId);
		if (!page) return;
		const [item] = page.items;
		if (!page.next && page.items.length <= 1 &&
			(!item || (item.kind === "dm" && item.with.length === 1 && recentAgent(item)?.agentId === agentId))) return page;
		missed({ refused: { reason: "unreadable" } });
	};
	/** How far the person read each conversation in this window, which the
	 * backend may not have been told yet when it is next read. */
	const heard = new Map<string, number>();
	/** `row` read as far as this window read it: one read through its newest
	 * message waits for nothing. */
	const asHeard = (row: TeamRecentConversation): TeamRecentConversation => {
		const seq = heard.get(row.conversation);
		if (seq === undefined || seq <= row.lastReadSeq) return row;
		return { ...row, lastReadSeq: seq, unread: seq >= row.newest.seq ? 0 : row.unread };
	};
	/** Reads the rows `check` of `older` again, and answers what stays of
	 * `older`. A host that finds one conversation keeps no unchecked row over a
	 * `gap`: a quiet one is resolved when its column opens. */
	const refreshOlder = async (
		older: TeamRecentConversation[],
		check: ReadonlySet<TeamRecentConversation>,
		gap: boolean,
		cursor?: TeamRecentPlace,
	) => {
		if (workspace?.directWith) {
			const kept: TeamRecentConversation[] = [];
			for (const row of older) {
				const agentId = check.has(row) ? recentAgent(row)?.agentId : undefined;
				if (!agentId) {
					if (!gap) kept.push(row);
					continue;
				}
				const page = await readWith(agentId);
				if (!page) return undefined;
				const [item] = page.items;
				if (item?.conversation === row.conversation) kept.push(asFirstSeen(item));
			}
			return kept;
		}
		const pending = new Map<string, number>();
		older.forEach((row, index) => {
			if (check.has(row)) pending.set(row.conversation, index);
		});
		for (let at = PAGE; cursor && pending.size && at < MOST; at += PAGE) {
			const page = await ask(cursor);
			if (!page) return undefined;
			for (const row of page.items) {
				const index = pending.get(row.conversation);
				if (index === undefined) continue;
				older[index] = asFirstSeen(row);
				pending.delete(row.conversation);
			}
			if (page.next?.conversation === cursor.conversation) break;
			cursor = page.next;
		}
		return older;
	};
	/** Reads the newest page. */
	const read = async (gap: boolean) => {
		const mine = run;
		if (!mine) return;
		mine.turn = mine.turn.then(async () => {
			const started = ++readStarted;
			// What is told from here on is for the next read, and what this one
			// fails to check is for the one after it.
			const told = new Set(changedRows);
			changedRows.clear();
			const missedThem = () => {
				for (const conversation of told) changedRows.add(conversation);
			};
			const page = await ask();
			if (!page) return missedThem();
			const items = page.items.map(asFirstSeen);
			const end = page.next;
			const inPage = new Set(items.map((item) => item.conversation));
			// What changed stands above what did not. So beyond a page with a
			// conversation that is as it was, what was read before still stands;
			// beyond any other there may be more that is new.
			const newest = new Map(rows.map((row) => [row.conversation, row.newest.seq]));
			const joins = items.some((item) => newest.get(item.conversation) === item.newest.seq);
			const older = end && (joins || (gap && workspace?.directWith))
				? rows.filter((row) => row.newest.atMs <= end.atMs && !inPage.has(row.conversation)) : [];
			// Reads on another screen, withdrawals, resends and closed questions
			// change neither the order nor the sequence, and a gap can carry any
			// of them: it checks each row with a badge or a wait.
			const check = new Set(older.filter((row) => told.has(row.conversation) ||
				(gap && (row.unread > 0 || row.asking || newestIsReaders(row)))));
			const retained = await refreshOlder(older, check, gap, end);
			if (!retained || mine !== run) return missedThem();
			if (retained.length === 0 || (gap && workspace?.directWith)) next = end;
			rows = [...items, ...retained].slice(0, MOST).map(asHeard);
			freshRead = started;
			since ??= performance.now();
			if (rows.length > 0) options.shown(profile);
			become("ready");
			if (workspace?.directWith && (rows.length !== newest.size || items.some((row) => !newest.has(row.conversation)))) {
				asks?.relist?.();
			}
		});
		await mine.turn;
	};
	/** Reads the page after the last one, when there is one. */
	const more = async () => {
		const mine = run;
		const cursor = next;
		if (!mine || !cursor || !hasMore()) return;
		mine.turn = mine.turn.then(async () => {
			// Several columns can ask for the same page before the first read completes.
			if (run !== mine || next !== cursor || state !== "ready") return;
			const page = await ask(cursor);
			if (!page) return;
			const held = new Set(rows.map((row) => row.conversation));
			rows = [...rows, ...page.items.filter((item) => !held.has(item.conversation))].slice(0, MOST);
			next = page.next?.conversation === cursor.conversation || rows.length === held.size ? undefined : page.next;
			changed();
			// Each of them can be picked: the view lists them too.
			if (rows.length > held.size) asks?.relist?.();
		});
		await mine.turn;
	};
	/** Reads older conversations until each that `hits` are in is listed: only
	 * those say who they are with, and open. False when the list is full. */
	const listAll = async (hits: readonly TeamMessage[]) => {
		for (;;) {
			const listed = new Set(rows.map((row) => row.conversation));
			if (hits.every((hit) => listed.has(hit.conversation))) return true;
			const cursor = next;
			await more();
			if (next === cursor) return rows.length < MOST;
		}
	};
	return {
		start() {
			run = { turn: Promise.resolve() };
			if (state !== "ready") become("reading");
			void open();
		},
		stop() {
			run?.unwatch?.();
			clearTimeout(run?.timer);
			clearTimeout(run?.busy);
			clearTimeout(run?.silence);
			run = undefined;
			failures = 0;
			since = undefined;
		},
		more,
		/** What was said there can be searched now. */
		searches: () => state === "ready" && workspace?.search === true,
		/** The newest messages there that hold `text`. */
		async search(text: string): Promise<DirectSearched> {
			if (state === "old" || state === "unreachable") return state;
			if (state !== "ready") return "reading";
			const asked = workspace;
			// Nobody said anything there yet.
			if (!asked || !asks) return { hits: [], more: false };
			if (!asked.search) return "old";
			const answer = await asks.client.query(asked.organization, { read: "search", text, kinds: ["dm"], limit: PAGE });
			if (asked !== workspace) return "reading";
			if (!("answer" in answer) || answer.answer !== "found") return "unreachable";
			const all = await listAll(answer.hits);
			if (asked !== workspace) return "reading";
			return { hits: answer.hits, more: answer.more, ...(answer.complete && all ? {} : { part: true as const }) };
		},
		/** A supporting host reads only the person's DM with this agent. An
		 * empty answer alone lets an open column offer the first write. */
		async find(agentId: string) {
			const mine = run;
			if (!mine || !workspace?.directWith) return;
			let absent = false;
			mine.turn = mine.turn.then(async () => {
				if (run !== mine || state !== "ready" || !workspace?.directWith) return;
				if (rows.some((row) => row.with.some((party) => party.agentId === agentId))) return;
				const page = await readWith(agentId);
				if (!page) return;
				const [item] = page.items;
				if (!item) {
					absent = true;
					return;
				}
				rows = [asHeard(item), ...rows.filter((row) => row.conversation !== item.conversation)].slice(0, MOST);
				changed();
				asks?.relist?.();
			});
			await mine.turn;
			return absent;
		},
		read: () => ({ state, rows, next: hasMore() || workspace?.directWith ? next : undefined, more: hasMore() }),
		readProgress: () => ({ started: readStarted, completed: freshRead }),
		workspace: () => workspace,
		/** Asks the backend now rather than after the pause it is in, when it
		 * was not read. */
		again() {
			if (!run || run.unwatch || state === "ready") return;
			become("reading");
			void open();
		},
		/** The person read `conversation` up to `seq` here. */
		heardReadMark(conversation: string, seq: number) {
			if (seq <= (heard.get(conversation) ?? 0)) return;
			heard.set(conversation, seq);
			rows = rows.map(asHeard);
			changed();
		},
		/** Asks for the workspace now, when there was none: the backend makes it
		 * with the first conversation. */
		async reach() {
			if (workspace) return;
			// Finish any poll started before the open without overlapping it.
			if (run?.checking) await run.checking;
			if (workspace) return;
			if (run) return open("afterOpen");
			const word = await options.status(profile, "afterOpen");
			if (word.says === "open") enter(word);
		},
	};
}

export type DirectConversations = ReturnType<typeof createDirectConversations>;

export function createDirectConversations(options: DirectConversationsOptions) {
	const listeners = new Set<() => void>();
	const lists = new Map<string, { source: DirectSource; list: ReturnType<typeof createBackendList> }>();
	const told = new Set<string>();
	const seenConversations = new Set<string>();
	const visibility = options.visibility ?? documentVisibility;
	const visibilityListeners = new Set<() => void>();
	/** How many lists show, how many background watchers (e.g. pending kept
	 *  desktop alerts) hold it open while hidden, and whether it runs now. */
	let showing = 0;
	let background = 0;
	let running = false;
	let stopHearing = () => {};
	let state: DirectConversationsState = { rows: [], unread: 0, asking: 0, sources: [], more: false };
	const listVisibility: PageVisibility = {
		visible: () => background > 0 || visibility.visible(),
		onChange(listener) {
			visibilityListeners.add(listener);
			return () => {
				visibilityListeners.delete(listener);
			};
		},
	};
	const notifyVisibility = () => {
		for (const listener of [...visibilityListeners]) listener();
	};

	const changed = () => {
		const held = [...lists.values()].map(({ source, list }) => {
			const notSent = options
				.kept(source.profile)
				.list()
				.filter((post) => post.notSent);
			return { source, notSent, organization: list.workspace()?.organization, ...list.read() };
		});
		const organizations = new Map(
			held.flatMap(({ source, organization }) => (organization ? [[source.profile, organization] as const] : [])),
		);
		const rows = held
			.flatMap(({ source, rows: own, notSent: posts }) => {
				const notSent = new Set(posts.map((post) => post.conversation));
				return own.map(
					(row): DirectConversation => ({
						...row,
						key: directKey(source.profile, row.conversation),
						source,
						notSent: notSent.has(row.conversation),
					}),
				);
			})
			.sort((a, b) => b.newest.atMs - a.newest.atMs);
		state = {
			rows,
			unread: rows.reduce((all, row) => all + row.unread, 0),
			asking: rows.reduce((all, row) => all + (row.asking ?? 0), 0),
			sources: held.map(({ source, state: is, rows: own, notSent, next }) => {
				const inSight = new Set(own.map((row) => row.conversation));
				return {
					...source,
					state: is,
					...(next ? { next } : {}),
					notSent: notSent.filter((post) => !inSight.has(post.conversation)),
				};
			}),
			more: held.some(({ state, more }) => state === "ready" && more),
		};
		// Decide once when a conversation first appears on a backend, after
		// `state` includes it and before listeners render Work or Quick Message.
		if (options.onConversation) {
			for (const row of rows) {
				const organization = organizations.get(row.source.profile);
				if (!organization) continue;
				const key = conversationKey(organization, row.conversation);
				const seenKey = `${row.source.profile}\n${key}`;
				if (seenConversations.has(seenKey)) continue;
				seenConversations.add(seenKey);
				const agentId = row.with.find((party) => party.kind === "agent" && party.agentId)?.agentId;
				if (!agentId) continue;
				options.onConversation({ profile: row.source.profile, agentId, key });
			}
		}
		for (const listener of listeners) listener();
	};
	const own: DirectConversationsOptions = {
		...options,
		visibility: listVisibility,
		shown(profile) {
			if (profile === LOCAL_BACKEND_PROFILE || told.has(profile)) return;
			told.add(profile);
			options.shown(profile);
		},
	};

	const follow = () => {
		const run = background > 0 || (showing > 0 && visibility.visible());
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
			const was = [...lists.values()].map(({ source }) => source);
			const same = ({ profile, server }: DirectSource, at: number) =>
				was[at]?.profile === profile && was[at].server === server;
			if (sources.length === was.length && sources.every(same)) return;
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
		/** Keeps the list current until the returned function is called.
		 *  With `background`, keeps watching even while the window is hidden
		 *  (e.g. to withdraw pending desktop alerts read on another device). */
		watch(watchOptions?: { background?: boolean }) {
			let over = false;
			const isBackground = watchOptions?.background === true;
			const totalBefore = showing + background;
			const visibleBefore = listVisibility.visible();
			if (isBackground) background += 1;
			else showing += 1;
			if (totalBefore === 0) {
				const stops = [
					visibility.onChange(() => {
						follow();
						notifyVisibility();
					}),
					options.onKept(changed),
				];
				if (options.followSources) stops.push(options.followSources());
				stopHearing = () => {
					for (const stop of stops) stop();
				};
				changed();
			}
			follow();
			if (listVisibility.visible() !== visibleBefore) notifyVisibility();
			return () => {
				if (over) return;
				over = true;
				const wasVisible = listVisibility.visible();
				if (isBackground) background -= 1;
				else showing -= 1;
				if (showing + background === 0) stopHearing();
				follow();
				if (listVisibility.visible() !== wasVisible) notifyVisibility();
			};
		},
		/** True only for a confirmed empty lookup on this backend. */
		findWith: (profile: string, agentId: string) => lists.get(profile)?.list.find(agentId),
		/** Reads older ones. */
		async more(profile?: string) {
			if (profile !== undefined) return lists.get(profile)?.list.more();
			await Promise.all([...lists.values()].map(({ list }) => list.more()));
		},
		/** `profile`'s backend can search what was said there now. */
		searches: (profile: string) => lists.get(profile)?.list.searches() === true,
		/** Searches what was said on `profile`'s backend for `text`. */
		search: (profile: string, text: string): Promise<DirectSearched> =>
			lists.get(profile)?.list.search(text) ?? Promise.resolve("unreachable"),
		/** The workspace a backend's conversations are in, once it was reached. */
		workspaceOf: (profile: string): DirectWorkspace | undefined => lists.get(profile)?.list.workspace(),
		/** Monotonic backend `recent` read counters for `profile` (`started` at
		 *  the start of each `ask()`, `completed` once its rows landed). */
		readProgress: (profile: string): { readonly started: number; readonly completed: number } =>
			lists.get(profile)?.list.readProgress() ?? { started: 0, completed: 0 },
		/** The person asked to try again: `profile`'s backend, or without one
		 * every backend that was not read, is asked now. */
		again(profile?: string) {
			for (const [id, { list }] of lists) if (profile === undefined || id === profile) list.again();
		},
		/** The person read a conversation of `profile`'s up to `seq` in this
		 * window: it waits no longer, also before its backend was told. */
		heardReadMark(profile: string, conversation: string, seq: number) {
			lists.get(profile)?.list.heardReadMark(conversation, seq);
		},
		/** The person's conversation with an agent, for them to write first: the
		 * same one each time, or why there is none. Once it resolves,
		 * `workspaceOf` has its client. */
		async openWith(profile: string, agentId: string): Promise<OpenedConversation | TeamRefused> {
			const opened = await options.openWith(profile, agentId);
			if (!("refused" in opened)) await lists.get(profile)?.list.reach();
			return opened;
		},
	};
}

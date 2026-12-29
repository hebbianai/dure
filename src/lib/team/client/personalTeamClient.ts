// The TeamClient port over this computer's personal workspace (#2651): its
// host is the backend that runs the person's agents, reached over the app's
// local link (`hub_personal`). Nobody else is in it and nobody signs there,
// so nothing is checked here beyond being read: each message is shown as
// the person's own or as an agent's, by whom the host says it is from. Who
// is in it comes from the person's direct conversations with their agents.
import {
	readHostAnswer,
	readHostReply,
	readHostWatched,
	readTeamError,
	type TeamAnswer,
	type TeamCommand,
	type TeamMark,
	type TeamQuery,
	type TeamRefused,
	type TeamWatched,
} from "@/lib/team/client/contract";
import { readHostDocument } from "@/lib/team/client/hostDocument";
import { createPostSettling, isPlainPost, type KeptPosts } from "@/lib/team/client/keptPosts";
import { unread } from "@/lib/team/client/reads";
import type { TeamRecentPlace } from "@/lib/team/client/recentContract";
import type { JoinedWorkspace, TeamClient } from "@/lib/team/client/teamClient";
import { record } from "@/lib/team/client/wireReaders";
import type { OrganizationId, PrincipalId, TeamAgent, TeamPrincipal } from "@/lib/team/teamModel";

/** The backend's operations on the workspace, as the window sends them.
 * Each resolves to the backend's answer and rejects with its error when the
 * backend was not reached or would not take the request. */
export interface PersonalCalls {
	/** `reads`: the message features asked for (`messageFeatures`). */
	query(query: unknown, reads?: readonly string[]): Promise<unknown>;
	command(command: unknown): Promise<unknown>;
	/** What was logged after `cursor`, or from now on without one: the
	 * backend waits a few seconds for something before it answers. */
	watch(cursor: string | undefined, limit: number, reads?: readonly string[]): Promise<unknown>;
}

/** Which workspace it is, as the backend's status says. */
export interface PersonalWorkspaceFacts {
	organization: OrganizationId;
	person: PrincipalId;
	/** The message features its backend and this app both know. */
	reads?: readonly string[];
}

/** An agent this app knows the backend runs: its id there, its name, and
 * what its mark shows. */
export interface KnownAgent {
	id: string;
	name: string;
	/** What its handle is made of where that is not its name. */
	handle?: string;
	/** Who it is in the workspace, where that is known without asking. */
	principal?: PrincipalId;
	provider?: TeamAgent["provider"];
	state?: TeamAgent["state"];
}

export interface PersonalClientOptions {
	/** This backend's agents as the app knows them now. */
	known(): readonly KnownAgent[];
	/** Work supplies its own recent DM list, even when that list is empty. */
	knownFromRecent?: boolean;
	/** What the person is called in their own workspace. */
	personName: string;
	/** Whether the window is seen: a window nobody sees watches nothing. */
	visible?(): boolean;
	/** Tells when the window is seen again; returns how it stops telling. */
	onVisible?(seen: () => void): () => void;
	/** The caller can check the host after a missed watch. */
	onAway?(failure: TeamRefused): void;
	/** Where the person's posts are kept until the host answers them. Without
	 * it a post without an answer stays with whoever wrote it. */
	kept?: KeptPosts;
	/** The least time a watch takes: after one that a host answered sooner, the
	 * rest of it passes before the next. The gap that begins a watch is
	 * followed at once. */
	paceMs?: number;
	restartMs?: number;
	maxRestartMs?: number;
}

/** One that watches the workspace. */
interface Watcher {
	onWatched(watched: TeamWatched): unknown;
	/** Nothing was told to it yet. */
	fresh: boolean;
	/** What it does with what it was told last. */
	taking: Promise<unknown>;
}

/** What one that comes to a watch already held is told first. */
const FIRST: TeamWatched = { gap: true, events: [] };

/** The most events one watch page asks for. */
const WATCH_LIMIT = 100;
/** Bound a people read like the store's conversation list, even if a
 * backend keeps returning new cursors. */
const RECENT_PAGES = 64;
/** The least time between a watch that failed and the next, doubling up to
 * the longest while it fails. */
const RESTART_MS = 1_000;
const MAX_RESTART_MS = 30_000;

export const UNREADABLE: TeamRefused = { refused: { reason: "unreadable" } };
const ELSEWHERE: TeamRefused = { refused: { reason: "unknown_organization" } };
/** What a personal workspace has no use for: nothing is kept unsent, signed
 * or taken down there. */
const NOT_HERE: TeamRefused = { refused: { reason: "unsupported" } };

/** A request's answer read by `read`, its refusal, or why it got none. */
export async function reached<T>(
	request: () => Promise<unknown>,
	read: (answered: Record<string, unknown>) => T | TeamRefused,
): Promise<T | TeamRefused> {
	let answered: unknown;
	try {
		answered = await request();
	} catch (error) {
		return readTeamError(error);
	}
	return readHostDocument(answered, read);
}

/** The core's command, without what only the view uses: the message it
 * shows by its author, the thread it shows it in, and what a file is beyond
 * its id. */
function hostCommand(command: TeamCommand): unknown {
	switch (command.do) {
		case "post": {
			const { target: _target, attachments, ...document } = command;
			return attachments?.length ? { ...document, attachments: attachments.map(({ id }) => id) } : document;
		}
		case "edit":
		case "delete": {
			const { target: _target, thread: _thread, ...document } = command;
			return document;
		}
		default:
			return command;
	}
}

/** What a mention of `name` is written as: its words in lower case, joined
 * by dashes; another one's handle gets a number. */
export function handles(names: readonly string[]): string[] {
	const taken = new Set<string>();
	return names.map((name) => {
		const base =
			name
				.toLowerCase()
				.replace(/[^a-z0-9]+/gu, "-")
				.replace(/^-+|-+$/gu, "") || "agent";
		let handle = base;
		for (let next = 2; taken.has(handle); next += 1) handle = `${base}-${next}`;
		taken.add(handle);
		return handle;
	});
}

export function createPersonalTeamClient(
	workspace: PersonalWorkspaceFacts,
	calls: PersonalCalls,
	options: PersonalClientOptions,
): TeamClient {
	const { organization, person } = workspace;
	const asking = workspace.reads ? ([workspace.reads] as const) : [];
	const mark: TeamMark = (message) => (message.author === person ? "local" : "agent");
	const here = (asked: OrganizationId) => asked === organization;
	const query = async (asked: TeamQuery) => {
		const answer = await reached(
			() => calls.query(asked, ...asking),
			(doc) => readHostAnswer(doc.answer, mark),
		);
		if ("answer" in answer && answer.answer === "messages") posts?.read(answer);
		return answer;
	};
	const command = (change: TeamCommand) =>
		reached(
			() => calls.command(hostCommand(change)),
			(doc) => readHostReply(doc.reply),
		);
	const posts = options.kept && createPostSettling(options.kept, { query, post: command }, person);

	/** Work already has the principals from its list. The window's unread
	 * count and alerts also need agents not in the app's projects. */
	const people = async (): Promise<TeamAnswer | TeamRefused> => {
		const known = options.known();
		const byId = new Map(known.map((agent) => [agent.id, agent]));
		const found = new Map<string, { principal: PrincipalId; agent: KnownAgent }>();
		for (const agent of known) {
			if (agent.principal !== undefined && agent.principal !== person)
				found.set(agent.id, { principal: agent.principal, agent });
		}
		if (!options.knownFromRecent && (known.length === 0 || known.some((agent) => agent.principal === undefined))) {
			let after: TeamRecentPlace | undefined;
			for (let page = 0; page < RECENT_PAGES; page += 1) {
				const answer = await query({ read: "recent", kinds: ["dm"], limit: 100, ...(after ? { after } : {}) });
				// Let the store retry a busy or unreachable host without losing senders.
				if (unread(answer)) return answer;
				// Older hosts may not serve this read. Keep whoever we could name.
				if ("refused" in answer || answer.answer !== "recent") break;
				for (const row of answer.items) {
					if (row.kind !== "dm") continue;
					for (const { kind, agentId, principal, name, provider } of row.with) {
						if (kind !== "agent" || !agentId || principal === person || found.has(agentId)) continue;
						const agent = byId.get(agentId) ?? {
							id: agentId,
							name: name || agentId,
							...(provider ? { provider } : {}),
						};
						found.set(agentId, { principal, agent });
					}
				}
				const { next } = answer;
				if (!next || (after?.atMs === next.atMs && after.conversation === next.conversation)) break;
				after = next;
			}
		}
		const agents = [...found.values()];
		const [own, ...theirs] = handles([options.personName, ...agents.map(({ agent }) => agent.handle ?? agent.name)]);
		const listed: TeamPrincipal[] = [
			{ kind: "person", id: person, name: options.personName, handle: own, role: "owner" },
			...agents.map(
				({ principal, agent }, index): TeamPrincipal => ({
					kind: "agent",
					id: principal,
					name: agent.name,
					handle: theirs[index],
					owner: person,
					agentId: agent.id,
					...(agent.provider ? { provider: agent.provider } : {}),
					...(agent.state ? { state: agent.state } : {}),
				}),
			),
		];
		return { answer: "people", people: listed };
	};

	/** Who watches the workspace now. One watch is held for all of them:
	 * the list and the open conversation read the same host. */
	const watchers = new Set<Watcher>();
	let held: { stop(): void; current(): boolean; wake(): void } | undefined;
	/** Tells `watcher` of `watched` once it took in what it was told before,
	 * unless it stopped watching by then. The first it is told is a gap: it
	 * has read nothing yet. One that fails to take in a page stops nobody's
	 * watch, its own included. */
	const tell = (watcher: Watcher, watched: TeamWatched): Promise<unknown> => {
		const page = watcher.fresh ? { ...watched, gap: true } : watched;
		watcher.fresh = false;
		if (!page.gap && page.events.length === 0) return watcher.taking;
		watcher.taking = watcher.taking
			.then(() => watchers.has(watcher) && watcher.onWatched(page))
			.catch((error: unknown) => {
				// The shared cursor moved, but this reader still owes a read.
				watcher.fresh = true;
				console.error("[team] A watch's page was not taken in", error);
			});
		return watcher.taking;
	};
	/** Watches the host until it is stopped: one watch after another, each
	 * from where the last ended. */
	const holdWatch = () => {
		const restartMs = options.restartMs ?? RESTART_MS;
		const maxRestartMs = options.maxRestartMs ?? MAX_RESTART_MS;
		const visible = options.visible ?? (() => true);
		let stopped = false;
		let running = false;
		/** The last watch was answered: its cursor is a place in the host's log. */
		let answering = false;
		let cursor: string | undefined;
		let gapBefore = false;
		let timer: ReturnType<typeof setTimeout> | undefined;
		let wait = restartMs;
		const after = (pauseMs: number) => {
			timer = setTimeout(() => {
				timer = undefined;
				void next();
			}, pauseMs);
		};
		/** Asked again after a while, longer each time until it answers. */
		const later = () => {
			if (stopped || timer !== undefined) return;
			after(wait);
			wait = Math.min(wait * 2, maxRestartMs);
		};
		const next = async () => {
			if (stopped || running) return;
			// Unseen, it waits to be seen; what came meanwhile is read then.
			if (!visible()) {
				answering = false;
				return;
			}
			// It takes the place of one that waits its turn.
			clearTimeout(timer);
			timer = undefined;
			running = true;
			try {
				await turn();
			} finally {
				running = false;
			}
			if (!stopped && timer === undefined) void next();
		};
		/** One watch and what is done with its page. A pause it leaves
		 * behind comes before the next. */
		const turn = async () => {
			const from = performance.now();
			let answered: unknown;
			try {
				answered = await calls.watch(cursor, WATCH_LIMIT, ...asking);
			} catch (error) {
				if (stopped) return;
				answering = false;
				options.onAway?.(readTeamError(error));
				if (visible()) later();
				return;
			}
			if (stopped) return;
			if (!visible()) {
				answering = false;
				return;
			}
			const early = (options.paceMs ?? 0) - (performance.now() - from);
			const doc = record(answered);
			const page = doc && doc.refused === undefined ? readHostWatched(doc.answer, mark) : UNREADABLE;
			if ("refused" in page) {
				// Watched anew from now on: the gap that starts it reads again,
				// and is a first one.
				const anew = cursor !== undefined;
				cursor = undefined;
				answering = false;
				gapBefore = false;
				later();
				return anew ? undefined : options.onAway?.(page);
			}
			// Even an empty first page may start beyond what was last read.
			// All existing readers need the gap, including an open timeline.
			if (!answering) for (const watcher of watchers) watcher.fresh = true;
			cursor = page.cursor;
			answering = true;
			// The host is there: what became of a post without an answer is
			// asked before the view reads again.
			const settled = posts?.waits() === true && (await posts.settle());
			if (stopped) return;
			const watched: TeamWatched = settled ? { ...page.watched, gap: true } : page.watched;
			for (const told of watched.events) if ("message" in told) posts?.read({ messages: [told.message] });
			await Promise.all([...watchers].map((watcher) => tell(watcher, watched)));
			if (stopped) return;
			// A read may have paused the shared watch to check the backend.
			if (!visible()) {
				answering = false;
				return;
			}
			// A first watch, or one that was away, starts with a gap. A host
			// that answers one again and again is asked only after a while,
			// longer each time, as after a failure. Only a page that is no
			// gap makes the wait short again: a first gap leaves it as
			// failures made it.
			const { gap } = page.watched;
			const again = gap && gapBefore;
			gapBefore = gap;
			if (again) return later();
			if (gap) return;
			wait = restartMs;
			if (early > 0) after(early);
		};
		const stopSeeing = options.onVisible?.(() => void next()) ?? (() => {});
		void next();
		return {
			stop: () => {
				stopped = true;
				if (timer !== undefined) clearTimeout(timer);
				stopSeeing();
			},
			/** It holds a place in the host's log where somebody sees it. */
			current: () => answering && visible(),
			/** Asks now rather than after a pause. */
			wake: () => void next(),
		};
	};

	const joined: JoinedWorkspace = {
		id: organization,
		principal: person,
		personal: true,
		founded: true,
		manages: true,
		prompts: false,
	};

	return {
		workspaces: async () => [joined],
		query: async (asked, read) => {
			if (!here(asked)) return ELSEWHERE;
			return read.read === "people" ? people() : query(read);
		},
		command: async (asked, change) => {
			if (!here(asked)) return ELSEWHERE;
			return posts && isPlainPost(change) ? posts.post(change) : command(change);
		},
		watch: (asked, onWatched) => {
			if (!here(asked)) return () => {};
			const watcher: Watcher = { onWatched, fresh: true, taking: Promise.resolve() };
			watchers.add(watcher);
			held ??= holdWatch();
			// One that comes once the watch is held reads what is there now; the
			// rest is told with the next page, as to everyone. One that comes
			// while it waits to ask again need not wait: it was just found there.
			if (held.current()) void Promise.resolve().then(() => watcher.fresh && tell(watcher, FIRST));
			else held.wake();
			return () => {
				if (!watchers.delete(watcher) || watchers.size > 0) return;
				held?.stop();
				held = undefined;
			};
		},
		resetMemory: async (asked) => (here(asked) ? { reply: "done" } : ELSEWHERE),
		signAgain: async () => NOT_HERE,
		hello: async (asked) => {
			if (!here(asked)) return ELSEWHERE;
			return reached(
				() => calls.query({ read: "hello" }),
				(doc) => {
					const name = record(record(record(doc.answer)?.with)?.organization)?.name;
					return typeof name === "string" ? { name } : UNREADABLE;
				},
			);
		},
		unsent: async (asked) => (here(asked) ? (posts?.unsent() ?? []) : ELSEWHERE),
		tryAgain: async (asked, message) => (here(asked) ? (posts?.tryAgain(message) ?? null) : ELSEWHERE),
		tryAllAgain: async (asked, except) => (here(asked) && posts ? posts.tryAllAgain(except) : NOT_HERE),
		letGo: async (asked, message) => {
			if (here(asked)) posts?.letGo(message);
		},
		onUnsent: (asked, listener) => (here(asked) && options.kept?.onChange(listener)) || (() => {}),
		takeDown: async () => NOT_HERE,
	};
}

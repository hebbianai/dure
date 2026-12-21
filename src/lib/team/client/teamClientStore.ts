// The Channels view's client state over one TeamClient: it reads each
// joined workspace, keeps it current from the host's watch, and reads again
// whatever a watch gap may have left behind. It sequences requests only;
// every change to what it holds is a pure function in `workspaceState.ts`.
// It holds no React: a component subscribes to it.
import type {
	TeamAnswer,
	TeamChecked,
	TeamCommand,
	TeamEvent,
	TeamQuery,
	TeamRefused,
	TeamReply,
	TeamWatched,
} from "@/lib/team/client/contract";
import { createEarlierReads } from "@/lib/team/client/earlierReads";
import { createMemberReads, MEMBERS_PAGE } from "@/lib/team/client/memberReads";
import { inTurn, MAX_RETRY_MS, type Retries, retries, spread } from "@/lib/team/client/pacing";
import { createPeopleReads } from "@/lib/team/client/peopleReads";
import { type AskHost, UNREACHABLE, unread } from "@/lib/team/client/reads";
import type { FoundPlaceConflict } from "@/lib/team/client/placeConflicts";
import { createRelists, OPENED_MS, RELIST_MS } from "@/lib/team/client/groundRelists";
import { createReadMarks, documentVisibility, type PageVisibility } from "@/lib/team/client/readMarks";
import { anew, carried, type JoinedList, readJoined } from "@/lib/team/client/joinedList";
import type { TeamClient, TeamShownMessage } from "@/lib/team/client/teamClient";
import { createUnsentChanges } from "@/lib/team/client/unsentChanges";
import {
	noteChecked,
	applyWatched,
	conflictBegan,
	emptyWorkspace,
	type FollowUps,
	followUps,
	replayEvents,
	threadKey,
	withAnswer,
	withMemoryReset,
	withWritingAnyway,
	withReadMark,
	type WorkspaceState,
} from "@/lib/team/client/workspaceState";
import type {
	ConversationId,
	OrganizationId,
	PrincipalId,
	TeamChangeTaken,
	TeamOutcome,
	TeamRestored,
} from "@/lib/team/teamModel";

/** How many messages one read asks for. */
const PAGE = 50;
/** How many conversations one list page asks for, and the most pages read. */
const LIST_PAGE = 100;
const LIST_PAGES = 64;
/** How many pages of members past those held a search for someone to
 * write to reads in all, keeping none. */
const MEMBERS_SEARCHED = 20;
/** How many reads of one workspace a whole read has under way at once. The
 * device client lets a workspace have eight calls under way, across every
 * window: its watch holds one, showing a conversation reads three, and
 * what the person does needs some. A read refused as busy is asked again. */
const READS_AT_ONCE = 4;
/** How often a call the device client itself was too busy for is made, and
 * the wait before the next, longer each time and never the same for two
 * windows: the calls under way end soon. A host too busy says how long to
 * wait, and is left that long by the re-read. */
const BUSY_TRIES = 4;
const BUSY_WAIT_MS = 150;
/** A host too busy is waited for once where its wait is this short; past
 * it the re-read waits. */
const BRIEF_BUSY_MS = 5_000;

/** How many recent events are kept to replay after a read: the core's own
 * bound on how far behind a watcher may be (`watch::MAX_BEHIND`). */
const RECENT = 1_000;
/** The shortest time between two read marks of one conversation: every
 * team call is a dial through the relay, so marks are gathered and only
 * the newest place goes. */
const READ_MARK_MS = 3_000;

/** What the store keeps of one workspace's watch besides its state. */
interface Watching {
	stop: () => void;
	/** It was stopped: what it started (a re-read after a gap) ends. */
	stopped: boolean;
	/** Events lately applied, numbered as they were received (the host's
	 * log position stays with the device client), to replay over a read's
	 * answer. */
	recent: { at: number; event: TeamEvent }[];
	/** What this app's check found on the batches lately received, numbered
	 * with the events: an older read's answer does not take it back. */
	found: { at: number; checked: TeamChecked }[];
	/** How many events, batches with something found and resets there were. */
	received: number;
	/** When this app's record was last reset, counted with the events: what
	 * was read before says nothing of the record kept since. */
	reset: number;
	/** Counts the gaps: a read asked before the latest gap has nothing to
	 * replay over it, since what is shown is read again. */
	epoch: number;
	/** Roots whose reply count to read again, and whether the list and the
	 * people are due. */
	due: { roots: Map<string, { conversation: ConversationId; seq: number }>; list: boolean; people: boolean };
	flushing: boolean;
	/** The whole re-read under way, with its waits, and whether something
	 * since it last began (a gap, a reset) asks for another. */
	rereading?: { tries: Retries; again: boolean };
}

/** How long to wait before reading again after a host that could not be
 * reached, doubling up to the longest. */
const RETRY_MS = 1_000;
/** How soon who is in is read again while this app gives a host that went
 * back what it lost: its sender takes a turn every two seconds, and ends
 * within a few minutes. */
const SENDING_MS = 15_000;

/** A place the person read: a conversation up to a message. */
export interface ReadMark {
	organization: OrganizationId;
	conversation: ConversationId;
	seq: number;
}

/** One watch batch as the store applied it to a workspace. */
export interface AppliedWatch {
	organization: OrganizationId;
	before: WorkspaceState;
	watched: TeamWatched;
	after: WorkspaceState;
}

export type TeamClientState = JoinedList;

export function createTeamClientStore(
	client: TeamClient,
	options: {
		retryMs?: number;
		busyMs?: number;
		readMarkMs?: number;
		relistMs?: number;
		/** How soon who is in is read again while this app says it gives a
		 * host that went back what it lost. */
		sendingMs?: number;
		/** Told of every people answer taken, with what it tells of a host
		 * that went back (none where it tells nothing). */
		onPeople?(organization: OrganizationId, restored: TeamRestored | undefined): void;
		visibility?: PageVisibility;
		/** What the store before this one held: its workspaces stay named and in
		 * their place until this one listed them, with nothing of what is in
		 * them. */
		before?: TeamClientState;
	} = {},
) {
	const retryMs = options.retryMs ?? RETRY_MS;
	const busyMs = options.busyMs ?? BUSY_WAIT_MS;
	let state: TeamClientState = carried(options.before);
	const listeners = new Set<() => void>();
	/** Who hears each watch batch once it is applied. */
	const watchedListeners = new Set<(batch: AppliedWatch) => void>();
	/** Who hears each place the person read here. */
	const readListeners = new Set<(mark: ReadMark) => void>();
	const watching = new Map<OrganizationId, Watching>();
	/** For each workspace, how many list reads began, and the newest that
	 * was applied: an older list never replaces a newer one. */
	const lists = new Map<OrganizationId, { began: number; applied: number }>();
	/** Counts starts and stops, so an answer to an older start does nothing. */
	let generation = 0;
	/** Started and not stopped since: only then does a refresh list again. */
	let running = false;
	/** What the view shows, read again after a watch gap. */
	const shown = new Map<OrganizationId, { conversations: Set<ConversationId>; threads: Set<string> }>();

	const stopWatching = () => {
		for (const watch of watching.values()) watch.stop();
		watching.clear();
		for (const timer of whileSending.values()) clearTimeout(timer);
		whileSending.clear();
	};
	/** While this app gives a host that went back what it lost, who is in is
	 * read again now and then: the giving can end with nothing the host's
	 * log tells of, and the window would say it goes on. */
	const whileSending = new Map<OrganizationId, ReturnType<typeof setTimeout>>();
	const readAgainWhileSending = (organization: OrganizationId) => {
		if (whileSending.has(organization) || !state.workspaces.get(organization)?.restored?.sending) return;
		const mine = generation;
		const timer = setTimeout(() => {
			whileSending.delete(organization);
			const watch = watching.get(organization);
			if (mine !== generation || !watch || watch.stopped) return;
			void people.changed(organization, () => mine === generation && !watch.stopped);
		}, options.sendingMs ?? SENDING_MS);
		whileSending.set(organization, timer);
	};
	const set = (next: TeamClientState) => {
		state = next;
		for (const listener of listeners) listener();
	};
	const update = (organization: OrganizationId, change: (held: WorkspaceState) => WorkspaceState) => {
		const held = state.workspaces.get(organization);
		if (!held) return;
		set({ ...state, workspaces: new Map(state.workspaces).set(organization, change(held)) });
	};
	const shownIn = (organization: OrganizationId) => {
		let entry = shown.get(organization);
		if (!entry) {
			entry = { conversations: new Set(), threads: new Set() };
			shown.set(organization, entry);
		}
		return entry;
	};

	/** A query's answer, with an unreachable host read as a refusal. One
	 * the device client itself was too busy for (it names no wait) is asked
	 * again a few times, while the store runs. */
	const ask = async (organization: OrganizationId, query: TeamQuery): Promise<TeamAnswer | TeamRefused> => {
		const mine = generation;
		let hostWaited = false;
		for (let tried = 1; ; tried += 1) {
			let answer: TeamAnswer | TeamRefused;
			try {
				answer = await client.query(organization, query);
			} catch {
				return UNREACHABLE;
			}
			if (!("refused" in answer) || answer.refused.reason !== "busy") return answer;
			const asked = answer.refused.retryAfterMs;
			let wait: number;
			if (asked === undefined) {
				// The device client's own: its calls under way end soon.
				if (tried >= BUSY_TRIES) return answer;
				wait = spread(busyMs * tried);
			} else {
				// The host's: waited for once, when briefly.
				if (hostWaited || asked > BRIEF_BUSY_MS) return answer;
				hostWaited = true;
				wait = spread(asked);
			}
			await new Promise((resume) => setTimeout(resume, wait));
			if (mine !== generation) return answer;
		}
	};
	/** Where the watch was when a read was asked for. */
	const askedAt = (organization: OrganizationId) => ({
		at: watching.get(organization)?.received ?? 0,
		epoch: watching.get(organization)?.epoch,
	});
	/** A read: its answer applied, then every event that came while it was
	 * asked for applied again over it, so whichever of the two came first
	 * they agree (each event applies the same however often it does). */
	const read = async (
		organization: OrganizationId,
		query: TeamQuery,
		asked: Parameters<typeof withAnswer>[2],
	) => {
		const when = askedAt(organization);
		return answered(organization, await ask(organization, query), asked, when);
	};
	/** `answer` applied as `read` applies it, the read asked for `when`. */
	const answered = (
		organization: OrganizationId,
		answer: TeamAnswer | TeamRefused,
		asked: Parameters<typeof withAnswer>[2],
		{ at, epoch }: ReturnType<typeof askedAt>,
	) => {
		// This device's person was found removed: the workspace is gone here,
		// and the workspaces are listed again without it.
		if ("refused" in answer && answer.refused.reason === "removed") void store.refresh();
		if ("refused" in answer && asked.read === "conversations") relists.after(organization, undefined);
		if (!("refused" in answer)) {
			const watch = watching.get(organization);
			// What came after it was asked; for a read asked before the latest
			// gap, everything since that gap (all the watch keeps), so it
			// never undoes what came since. The re-read the gap started
			// follows it all the same.
			const later = <Entry extends { at: number }>(entries: readonly Entry[]) =>
				watch?.epoch === epoch ? entries.filter((entry) => entry.at > at) : entries;
			const since = watch ? later(watch.recent).map((entry) => entry.event) : [];
			const found = watch ? later(watch.found).map((entry) => entry.checked) : [];
			// The watch asked for the list when those events came; a read from
			// before the gap asks for it only if it is the list.
			const acrossGap = !!watch && watch.epoch !== epoch;
			const again = answer.answer === "conversations" && relists.after(organization, answer.unasked ?? 0);
			let due: FollowUps | undefined;
			update(organization, (held) => {
				const noted = found.reduce(noteChecked, withAnswer(held, answer, asked));
				// Of the record as it was before the person reset it.
				const taken = watch && at < watch.reset ? { ...noted, memoryBroken: held.memoryBroken } : noted;
				const owed = followUps(taken, since);
				due = {
					...owed,
					conversations: (owed.conversations && !(acrossGap && asked.read !== "conversations")) || again,
					// Asked for when the event came, and no older answer is
					// taken over that one (`peopleReads`); but a read that
					// first found the host showing another membership asks
					// who is in, and what it lost.
					people:
						asked.read !== "people" &&
						conflictBegan(held, "checked" in answer ? answer.checked : undefined),
				};
				return keepShown(organization, replayEvents(taken, since));
			});
			if (due) enqueue(organization, due);
			if (asked.read === "people" && answer.answer === "people") {
				options.onPeople?.(organization, answer.restored);
				readAgainWhileSending(organization);
			}
		}
		return answer;
	};

	/** Every page of the conversations listed, applied as one list once all
	 * are read: a page refused leaves the list as it was, and so does a list
	 * a later one was applied over meanwhile (a gap's re-read). */
	const readConversations = async (organization: OrganizationId): Promise<TeamAnswer | TeamRefused> => {
		const when = askedAt(organization);
		const order = lists.get(organization) ?? { began: 0, applied: 0 };
		lists.set(organization, order);
		const mine = ++order.began;
		const items: Extract<TeamAnswer, { answer: "conversations" }>["items"][number][] = [];
		let memoryBroken = false;
		const placeConflicts: FoundPlaceConflict[] = [];
		const [unchecked, unasked]: [ConversationId[], number[]] = [[], []]; // Direct ones without a ground (D0 8.3).
		const found = (): { checked?: TeamChecked; unchecked?: readonly ConversationId[]; unasked?: number } => ({
			...(memoryBroken || placeConflicts.length
				? { checked: { ...(memoryBroken ? { memoryBroken } : {}), ...(placeConflicts.length ? { placeConflicts } : {}) } }
				: {}),
			...(unchecked.length ? { unchecked } : {}),
			...(unasked.length ? { unasked: unasked.reduce((all, one) => all + one) } : {}),
		});
		let after: ConversationId | undefined;
		for (let page = 0; page < LIST_PAGES; page += 1) {
			const answer = await ask(organization, {
				read: "conversations",
				...(after ? { after } : {}),
				limit: LIST_PAGE,
			});
			if ("refused" in answer || answer.answer !== "conversations")
				return answered(organization, answer, { read: "conversations", replace: true }, when);
			items.push(...answer.items);
			memoryBroken ||= answer.checked?.memoryBroken === true;
			placeConflicts.push(...(answer.checked?.placeConflicts ?? []));
			unchecked.push(...(answer.unchecked ?? []));
			unasked.push(...(answer.unasked ? [answer.unasked] : []));
			if (answer.next === undefined) {
				const whole: TeamAnswer = {
					answer: "conversations",
					items,
					...found(),
				};
				if (mine < order.applied) return whole;
				order.applied = mine;
				return answered(organization, whole, { read: "conversations", replace: true }, when);
			}
			// A host that does not go on gives no whole list.
			if (answer.next === after) break;
			after = answer.next;
		}
		// Cut off before its end (past the pages read, or a host that does
		// not go on): what was read is added, and nothing known is dropped.
		const partial: TeamAnswer = {
			answer: "conversations",
			items,
			...found(),
		};
		if (mine < order.applied) return partial;
		order.applied = mine;
		return answered(organization, partial, { read: "conversations", replace: false }, when);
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
	const askHost: AskHost = async (organization, query, asked) => {
		const when = askedAt(organization);
		return { answer: await ask(organization, query), take: (answer) => answered(organization, answer, asked, when) };
	};
	const members = createMemberReads(askHost, (organization, conversation) =>
		state.workspaces.get(organization)?.moreMembers.get(conversation),
	);
	const people = createPeopleReads(askHost, retryMs);
	const older = createEarlierReads(
		(organization, conversation) => state.workspaces.get(organization)?.timelines.get(conversation)?.messages[0]?.seq,
		(organization, conversation, range) =>
			read(organization, { read: "timeline", conversation, range, limit: PAGE }, { read: "timeline", conversation, range }),
	);
	/** Everything the workspace shows, read from the start: on joining it,
	 * and after a watch gap. Not reached when the host could not be
	 * reached, or was too busy, for some of it; then how long it asked to be
	 * left. */
	const readAll = async (organization: OrganizationId): Promise<{ reached: boolean; waitMs: number }> => {
		const first = await Promise.all([
			readConversations(organization),
			unsent.read(organization),
			people.read(organization),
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
		// What is shown first, a few at a time: the device client refuses a
		// workspace more calls than it lets be under way.
		const second = await inTurn<unknown>(
			[
				...[...view.conversations].map((conversation) => () => readTimeline(organization, conversation)),
				...[...view.threads].map((key) => () => {
					const [conversation, root] = key.split("\u0000");
					return readThread(organization, conversation, Number(root));
				}),
				// Also of one shown whose members could not be read so far.
				...[...new Set([...view.conversations, ...(held?.members.keys() ?? [])])].map(
					(conversation) => () => members.read(organization, conversation),
				),
				...[...(held?.listed.keys() ?? [])].map((conversation) => () => readGrants(organization, conversation)),
			],
			READS_AT_ONCE,
		);
		const waiting = [...first, ...second].flatMap((answer) => (unread(answer) ? [answer.refused] : []));
		return {
			reached: waiting.length === 0,
			waitMs: Math.max(0, ...waiting.map((notice) => notice.retryAfterMs ?? 0)),
		};
	};

	/** Reads everything again until one whole read finishes with the host
	 * reached and nothing meanwhile asked for another; only then is the
	 * workspace current again. After a whole read that missed some, `missed`
	 * is how long the host asked to be left. */
	const reread = async (organization: OrganizationId, watch: Watching, mine: number, missed?: number) => {
		if (watch.rereading) {
			// A gap or a reset: the host is there, so it is read at once.
			watch.rereading.again = true;
			watch.rereading.tries.wake();
			return;
		}
		const tries = retries(retryMs);
		const rereading = { tries, again: false };
		watch.rereading = rereading;
		// A watch stopped meanwhile (its workspace gone, or watched anew)
		// reads no more.
		const gone = () => mine !== generation || watch.stopped;
		try {
			if (missed !== undefined) await tries.wait(missed);
			for (;;) {
				if (gone()) return;
				rereading.again = false;
				const { reached, waitMs } = await readAll(organization);
				if (gone()) return;
				if (reached && !rereading.again) {
					update(organization, (current) => ({ ...current, stale: false }));
					return;
				}
				if (!reached) await tries.wait(waitMs);
			}
		} finally {
			watch.rereading = undefined;
		}
	};
	/** The first whole read of a workspace. A watch that opens tells a gap,
	 * and everything is read again; one another window runs already does not,
	 * so what was missed here is read again without. */
	const readFirst = async (organization: OrganizationId, mine: number) => {
		const watch = watching.get(organization);
		const epoch = watch?.epoch;
		const { reached, waitMs } = await readAll(organization);
		if (reached || !watch || watch.stopped || mine !== generation) return;
		if (watch.epoch === epoch && !watch.rereading) void reread(organization, watch, mine, waitMs);
	};

	/** Notes the reads a batch of events left due, and asks for them. */
	const enqueue = (organization: OrganizationId, due: FollowUps) => {
		const watch = watching.get(organization);
		if (!watch || (!due.conversations && !due.people && due.roots.length === 0)) return;
		watch.due.list ||= due.conversations;
		watch.due.people ||= due.people;
		for (const root of due.roots) watch.due.roots.set(threadKey(root.conversation, root.seq), root);
		flush(organization, watch);
	};

	/** The reads a batch of events left due, once the batch is applied. */
	const flush = (organization: OrganizationId, watch: Watching) => {
		if (watch.flushing) return;
		watch.flushing = true;
		queueMicrotask(() => {
			watch.flushing = false;
			const { roots, list, people: changed } = watch.due;
			watch.due = { roots: new Map(), list: false, people: false };
			if (list) void readConversations(organization);
			if (changed) {
				const mine = generation;
				void people.changed(organization, () => mine === generation && !watch.stopped);
			}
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
		// One watch a workspace: one already there, as a refresh and a start
		// that crossed leave it, is stopped rather than left unseen.
		watching.get(organization)?.stop();
		const watch: Watching = {
			stop: () => {},
			stopped: false,
			recent: [],
			found: [],
			received: 0,
			reset: 0,
			epoch: 0,
			due: { roots: new Map(), list: false, people: false },
			flushing: false,
		};
		watching.set(organization, watch);
		const unwatch = client.watch(organization, (watched) => {
			if (mine !== generation || watch.stopped) return;
			// Its person removed, the workspace is gone here: listed again, it
			// goes, and its watch with it.
			if (watched.removed) {
				void store.refresh();
				return;
			}
			if (watched.gap) {
				watch.epoch += 1;
				watch.recent = [];
				watch.found = [];
			}
			const numbered = watched.events.map((event) => {
				watch.received += 1;
				return { at: watch.received, event };
			});
			watch.recent = [...watch.recent, ...numbered].slice(-RECENT);
			if (watched.checked) {
				watch.received += 1;
				watch.found = [...watch.found, { at: watch.received, checked: watched.checked }].slice(-RECENT);
			}
			const before = state.workspaces.get(organization);
			update(organization, (held) => keepShown(organization, applyWatched(held, watched)));
			const after = state.workspaces.get(organization);
			// What is due is judged against what was held before the batch:
			// a conversation the list did not know yet, a root it holds.
			if (before) {
				const owed = followUps(before, watched.events);
				enqueue(organization, { ...owed, people: owed.people || conflictBegan(before, watched.checked) });
			}
			if (watched.gap) void reread(organization, watch, mine);
			if (before && after) {
				for (const listener of watchedListeners) listener({ organization, before, watched, after });
			}
		});
		const unhear = client.onUnsent?.(organization, () => void unsent.heard(organization));
		watch.stop = () => {
			watch.stopped = true;
			unwatch();
			unhear?.();
		};
	};

	const named = async (organization: OrganizationId, mine: number) => {
		let hello: { name: string } | TeamRefused;
		try {
			hello = await client.hello(organization);
		} catch {
			return;
		}
		if (mine !== generation || "refused" in hello) return;
		update(organization, (held) => ({ ...held, workspace: { ...held.workspace, name: hello.name } }));
	};

	/** A command's reply or refusal; undefined when the host could not be
	 * reached. */
	const command = async (
		organization: OrganizationId,
		change: TeamCommand,
	): Promise<TeamReply | TeamRefused | undefined> => {
		try {
			return await client.command(organization, change);
		} catch {
			return undefined;
		}
	};
	/** A command's outcome, as the view takes it. Read marks go through
	 * `markRead`, gathered. */
	const unsent = createUnsentChanges(client, (organization) => state.workspaces.get(organization), update);
	const send = async (
		organization: OrganizationId,
		change: Exclude<TeamCommand, { do: "mark_read" }>,
	): Promise<TeamOutcome<TeamChangeTaken>> => {
		const reply = await command(organization, change);
		await unsent.after(organization, change, reply);
		if (reply && "reply" in reply && reply.reply === "conversation")
			relists.opened(organization, () => !!state.workspaces.get(organization)?.listed.has(reply.id));
		return outcomeOf(reply);
	};
	/** A take-down's outcome, as the view takes it. */
	const takeDown = async (organization: OrganizationId, message: TeamShownMessage): Promise<TeamOutcome> => {
		try {
			return outcomeOf(await client.takeDown(organization, message));
		} catch {
			return outcomeOf(undefined);
		}
	};
	/** A change's outcome from its reply, its refusal, or no answer. */
	const outcomeOf = (reply: TeamReply | TeamRefused | undefined): TeamOutcome<TeamChangeTaken> => {
		if (reply === undefined) return { taken: false, notice: UNREACHABLE.refused };
		if ("refused" in reply) return { taken: false, notice: reply.refused };
		if (reply.reply === "conversation") return { taken: true, conversation: reply.id };
		if (reply.reply === "posted") return { taken: true, notDelivered: reply.notDelivered };
		if (reply.reply === "agent") return { taken: true, principal: reply.principal };
		return { taken: true };
	};
	const marks = createReadMarks({
		send: (organization, conversation, seq) =>
			command(organization, { do: "mark_read", conversation, seq }),
		show: (organization, conversation, seq) => {
			update(organization, (held) => withReadMark(held, conversation, seq));
			for (const listener of readListeners) listener({ organization, conversation, seq });
		},
		// What shows read may not be: the list says again.
		refused: (organization) => enqueue(organization, { conversations: true, people: false, roots: [] }),
		visibility: options.visibility ?? documentVisibility,
		intervalMs: options.readMarkMs ?? READ_MARK_MS,
		maxRetryMs: MAX_RETRY_MS,
	});
	/** `held` with each place shown read here, by the person here or told by
	 * another store: an answer or news that has not caught up with it does
	 * not undo it. */
	const keepShown = (organization: OrganizationId, held: WorkspaceState): WorkspaceState =>
		marks.shown(organization).reduce((next, [conversation, seq]) => withReadMark(next, conversation, seq), held);
	const relist = (organization: OrganizationId) => enqueue(organization, { conversations: true, people: false, roots: [] });
	const relists = createRelists(relist, options.relistMs ?? RELIST_MS, options.relistMs ?? OPENED_MS);

	const store = {
		getState: () => state,
		subscribe(listener: () => void) {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		/** Hears each watch batch once it is applied, with the workspace as
		 * held before and after it. */
		observeWatched(listener: (batch: AppliedWatch) => void) {
			watchedListeners.add(listener);
			return () => {
				watchedListeners.delete(listener);
			};
		},
		/** Reads who is in again as after a watch that told of a change. */
		readPeople: (organization: OrganizationId) => enqueue(organization, { conversations: false, people: true, roots: [] }),
		/** Hears each place the person read in this store's window. */
		observeReadMarks(listener: (mark: ReadMark) => void) {
			readListeners.add(listener);
			return () => {
				readListeners.delete(listener);
			};
		},
		/** The person read up to `seq` somewhere else, such as another window:
		 * shown here, and told to the host by whoever read it. */
		heardReadMark: ({ organization, conversation, seq }: ReadMark) => {
			marks.heard(organization, conversation, seq);
			update(organization, (held) => withReadMark(held, conversation, seq));
		},
		/** Reads every joined workspace and starts watching each. */
		async start() {
			running = true;
			stopWatching();
			marks.stop();
			marks.start();
			const mine = ++generation;
			// Stopped, or started again, while the list was on its way: nothing.
			const joined = await readJoined(client, retryMs, () => mine === generation);
			if (!joined) return;
			set({
				workspaces: new Map(joined.map((workspace) => [workspace.id, anew(workspace, state.workspaces.get(workspace.id))])),
				read: true,
			});
			for (const workspace of joined) watch(workspace.id, mine);
			// A name the device's record does not keep comes from the host's
			// hello; until it does, the view shows the workspace's id.
			for (const workspace of joined) {
				if (workspace.name === undefined) void named(workspace.id, mine);
			}
			await Promise.all(joined.map((workspace) => readFirst(workspace.id, mine)));
		},
		stop() {
			running = false;
			generation += 1;
			stopWatching();
			marks.stop();
			relists.stop();
		},
		/** Lists the workspaces again after a change to who is in, keeping
		 * what is held: one still listed keeps its state and its watch, one
		 * new is read and watched, one gone goes. With `organization`, its
		 * people and grants are read again too. Read marks are left alone. */
		async refresh(organization?: OrganizationId) {
			// A stopped store starts nothing again; one not started yet lists
			// everything once it starts.
			if (!running) return;
			const mine = generation;
			let joined: Awaited<ReturnType<TeamClient["workspaces"]>>;
			try {
				joined = await client.workspaces();
			} catch {
				return;
			}
			if (mine !== generation) return;
			const listed = new Set(joined.map((workspace) => workspace.id));
			const added = joined.filter((workspace) => !state.workspaces.has(workspace.id));
			for (const gone of state.workspaces.keys()) {
				if (listed.has(gone)) continue;
				watching.get(gone)?.stop();
				watching.delete(gone);
				shown.delete(gone);
				members.forget(gone);
			}
			set({
				workspaces: new Map(
					joined.map((workspace) => {
						const held = state.workspaces.get(workspace.id);
						return [
							workspace.id,
							held
								? { ...held, workspace: { ...workspace, name: workspace.name ?? held.workspace.name } }
								: emptyWorkspace(workspace),
						];
					}),
				),
				read: true,
			});
			for (const workspace of added) {
				watch(workspace.id, mine);
				if (workspace.name === undefined) void named(workspace.id, mine);
			}
			const again =
				organization && listed.has(organization) && !added.some((each) => each.id === organization)
					? [
							people.read(organization),
							read(
								organization,
								{
									read: "granted",
									resource: { scope: { in: "organization", id: organization }, kind: "organization", id: organization },
								},
								{ read: "granted" },
							),
						]
					: [];
			await Promise.all([...added.map((workspace) => readFirst(workspace.id, mine)), ...again]);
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
				if (!held?.members.has(conversation)) reads.push(members.read(organization, conversation));
				if (!held?.conversationGrants.has(conversation)) reads.push(readGrants(organization, conversation));
				await Promise.all(reads);
			} else {
				view.threads.add(threadKey(conversation, root));
				if (!held?.threads.has(threadKey(conversation, root))) await readThread(organization, conversation, root);
			}
		},
		/** One displayed page, without re-reading the workspace or its members. */
		refreshMessages(organization: OrganizationId, conversation: ConversationId, root?: number) {
			return root === undefined ? readTimeline(organization, conversation) : readThread(organization, conversation, root);
		},
		/** Lists a page more of a conversation's members (`memberReads`). */
		showMoreMembers: members.showMore,
		/** Resets this app's record of what it checked in `organization`, which
		 * does not hold. Once taken, everything shown is read again through
		 * what this app checks. */
		async resetMemory(organization: OrganizationId): Promise<TeamOutcome> {
			let reply: TeamReply | TeamRefused;
			try {
				reply = await client.resetMemory(organization);
			} catch {
				return { taken: false, notice: UNREACHABLE.refused };
			}
			if ("refused" in reply) return { taken: false, notice: reply.refused };
			update(organization, withMemoryReset);
			const watch = watching.get(organization);
			if (watch) {
				watch.received += 1;
				watch.reset = watch.received;
				void reread(organization, watch, generation);
			}
			return { taken: true };
		},

		/** The person writes in `conversation` though its host tells of it as
		 * another place: this window's to remember, and no one else's. */
		writeAnyway(organization: OrganizationId, conversation: ConversationId) {
			update(organization, (held) => withWritingAnyway(held, conversation));
		},

		sendsKeptEdit: unsent.sendsKeptEdit,
		tryAgain: unsent.tryAgain,
		tryAllAgain: unsent.tryAllAgain,
		closeRefused: unsent.close,
		/** A conversation both the person and `principal` read, for opening
		 * a direct conversation (`open_dm` names one): among the members
		 * already read, then the first page of each other channel's, then
		 * the pages past them, up to `MEMBERS_SEARCHED` in all, keeping only
		 * first pages. A read that was refused is said, unless one is found. */
		async sharedConversation(
			organization: OrganizationId,
			principal: PrincipalId,
		): Promise<ConversationId | TeamRefused | undefined> {
			const held = () => state.workspaces.get(organization);
			const shares = (conversation: ConversationId) =>
				held()?.members.get(conversation)?.includes(principal) ?? false;
			const known = () => [...(held()?.members.keys() ?? [])].find(shares);
			const found = known();
			if (found) return found;
			let refused: TeamRefused | undefined;
			// Refused for the whole workspace: no other read would do better.
			const whole = (answer: TeamRefused) => ["busy", "unavailable", "removed"].includes(answer.refused.reason);
			const listed = [...(held()?.listed.keys() ?? [])];
			for (const conversation of listed) {
				// Read meanwhile, by a conversation shown or an entry.
				if (held()?.members.has(conversation)) {
					if (shares(conversation)) return conversation;
					continue;
				}
				const answer = await members.read(organization, conversation);
				if ("refused" in answer) {
					if (whole(answer)) return known() ?? answer;
					refused ??= answer;
				} else if (shares(conversation)) return conversation;
			}
			let pages = MEMBERS_SEARCHED;
			for (const conversation of listed) {
				let after = held()?.moreMembers.get(conversation);
				while (after !== undefined && pages > 0) {
					pages -= 1;
					const answer = await ask(organization, {
						read: "channel_members",
						conversation,
						after,
						limit: MEMBERS_PAGE,
					});
					if ("refused" in answer) {
						if (answer.refused.reason === "removed") void store.refresh();
						if (whole(answer)) return known() ?? answer;
						refused ??= answer;
						break;
					}
					if (answer.answer !== "channel_members") break;
					if (answer.members.includes(principal)) return conversation;
					after = answer.next;
				}
			}
			return known() ?? refused;
		},
		/** Reads the messages before the oldest one held (`createEarlierReads`). */
		older,
		send,
		takeDown,
		/** The person read the conversation up to `seq`: shown at once, and
		 * told the host at most once per interval, never from a hidden
		 * window. */
		markRead: (organization: OrganizationId, conversation: ConversationId, seq: number) =>
			marks.mark(organization, conversation, seq),
	};
	return store;
}

export type TeamClientStore = ReturnType<typeof createTeamClientStore>;

// One joined workspace as this client knows it: its conversations, the
// windows of messages it has read, and how far it has watched the host's
// log. Every change is a pure function of the state and what the host
// answered, so the store only sequences requests.
import { deleteAfterRead, editedReceipt } from "@/lib/team/deliveryWait";
import type {
	TeamAnswer,
	TeamChecked,
	TeamEvent,
	TeamMessagePage,
	TeamMissing,
	TeamRange,
	TeamUnsentChange,
	TeamWatched,
} from "@/lib/team/client/contract";
import {
	afterWholeList,
	type PlaceConflicts,
	withPlaceConflicts,
	writingAnyway,
} from "@/lib/team/client/placeConflicts";
import type { JoinedWorkspace } from "@/lib/team/client/teamClient";
import type {
	ConversationId,
	PrincipalId,
	TeamConversationProgress,
	TeamListedConversation,
	TeamMessage,
	TeamPrincipal,
	TeamNotice,
	TeamRestored,
} from "@/lib/team/teamModel";

/** Messages read from one conversation's top level or one thread, by seq. */
export interface MessageWindow {
	messages: readonly TeamMessage[];
	/** Quiet interim progress projected for an unanswered direct conversation. */
	progress?: TeamConversationProgress;
	/** Older messages lie before the first one held. */
	older: boolean;
	/** The window reaches the newest message, so a new one joins it. */
	atLatest: boolean;
	/** The number of the newest message in its reach that could not be
	 * checked, and is not held. */
	missing?: number;
}

/** As the host lists it: its key is made where the view reads it. */
type Listed = Omit<TeamListedConversation, "granted" | "key">;

export interface WorkspaceState {
	workspace: JoinedWorkspace;
	/** What the host grants on the organization, once asked. */
	granted: readonly string[];
	people: ReadonlyMap<PrincipalId, TeamPrincipal>;
	listed: ReadonlyMap<ConversationId, Listed>;
	/** What the host grants in each conversation shown so far. */
	conversationGrants: ReadonlyMap<ConversationId, readonly string[]>;
	/** Who is in each conversation shown so far: the first page the host
	 * lists, and the further ones asked for. */
	members: ReadonlyMap<ConversationId, readonly PrincipalId[]>;
	/** Conversations with more members than those read, by where the next
	 * page goes on from. */
	moreMembers: ReadonlyMap<ConversationId, PrincipalId>;
	timelines: ReadonlyMap<ConversationId, MessageWindow>;
	/** Keyed by `threadKey`. */
	threads: ReadonlyMap<string, MessageWindow>;
	/** A watch gap: what is held may be behind, so read it all again. */
	stale: boolean;
	/** Those the watch named since its last gap whom the people didn't name
	 * then. Each is asked about once (`followUps`): one they never name, such
	 * as an agent this app no longer knows, costs one read. */
	unnamed: ReadonlySet<PrincipalId>;
	/** This app's own record of what it checked here does not hold: nothing
	 * shows as signed until the person resets it. */
	memoryBroken: boolean;
	/** The host shows another membership than this app followed: until the
	 * log is read to its end without that. */
	membershipConflict: boolean;
	/** What this app tells of the host having gone back, as the last people
	 * answer said it (D0 4.1 rule 4). */
	restored?: TeamRestored;
	/** `people` come from the log this app kept while the host is behind:
	 * they may be out of date. */
	peopleOutOfDate?: true;
	/** A host that went back has what it lost again: what was told of it is
	 * told no more. Until another notice comes. */
	restoreEnded?: true;
	/** The conversations the host tells of, or told of, as another place
	 * than this app holds them as. */
	placeConflicts: PlaceConflicts;
	/** Direct conversations the app has no ground for that hold messages of
	 * which none verified (D0 8.3), as the last list read said: Dure does
	 * not show them. */
	unchecked: ReadonlySet<ConversationId>;
	/** The person's changes the host has not answered, oldest first. */
	unsent: readonly TeamUnsentChange[];
	/** Those that did not go out: what the host refused since, which is only
	 * here, and the posts this device still keeps, with `notSent`. */
	refused: readonly (TeamUnsentChange & { id: string; notice: TeamNotice })[];
}

export const threadKey = (conversation: ConversationId, root: number) => `${conversation}\u0000${root}`;

export function emptyWorkspace(workspace: JoinedWorkspace): WorkspaceState {
	return {
		workspace,
		granted: [],
		people: new Map(),
		listed: new Map(),
		conversationGrants: new Map(),
		members: new Map(),
		moreMembers: new Map(),
		timelines: new Map(),
		threads: new Map(),
		stale: false,
		unnamed: new Set(),
		memoryBroken: false,
		membershipConflict: false,
		placeConflicts: new Map(),
		unchecked: new Set(),
		unsent: [],
		refused: [],
	};
}

const bySeq = (a: TeamMessage, b: TeamMessage) => a.seq - b.seq;

/** `incoming` laid over `held`: one message per seq, the newer copy kept. */
function mergeMessages(held: readonly TeamMessage[], incoming: readonly TeamMessage[]) {
	const merged = new Map(held.map((message) => [message.seq, message]));
	for (const message of incoming) merged.set(message.seq, message);
	return [...merged.values()].sort(bySeq);
}

/** A page read into a window: the newest page replaces it (what it held
 * may be stale), an older page extends it backwards, a newer one forwards. */
export function withPage(
	window: MessageWindow | undefined,
	range: TeamRange,
	answered: TeamMessagePage,
): MessageWindow {
	const page = { ...answered, messages: pageMessages(window, answered.messages) };
	if (range === "latest" || !window) {
		return withMissing(
			{
				messages: [...page.messages].sort(bySeq),
				...(page.progress ? { progress: page.progress } : {}),
				older: range === "latest" ? page.more : true,
				atLatest: true,
			},
			page.missing,
		);
	}
	const messages = mergeMessages(window.messages, page.messages);
	const nextProgress = "before" in range ? window.progress : page.progress;
	return withMissing(
		"before" in range
			? { ...window, messages, older: page.more }
			: {
					messages,
					...(nextProgress ? { progress: nextProgress } : {}),
					older: window.older,
					atLatest: !page.more,
					...(window.missing !== undefined ? { missing: window.missing } : {}),
				},
		page.missing,
	);
}

/** The newest page read again, into a window that keeps the older pages read
 * before it. They go when so much was said since that the two don't meet. */
export function withNewest(window: MessageWindow | undefined, page: TeamMessagePage): MessageWindow {
	const first = page.messages[0]?.seq;
	const last = window?.messages[window.messages.length - 1]?.seq;
	const meets = page.more && first !== undefined && last !== undefined && last >= first;
	return meets
		? withPage(window, { after: first - 1 }, { ...page, more: false })
		: withPage(window, "latest", page);
}

/** `window` with a message missing at `seq`: only the newest is told. */
function withMissing(window: MessageWindow, seq: number | undefined): MessageWindow {
	return seq === undefined ? window : { ...window, missing: Math.max(seq, window.missing ?? 0) };
}

/** A missing receipt can mean a failed lookup. Keep the last observation
 * for the same message so polling can continue. A removal is kept only where
 * the window holds the copy it replaces: the host's word, unverified, takes
 * the place of a message the view showed and adds none. */
function pageMessages(window: MessageWindow | undefined, messages: readonly TeamMessage[]): TeamMessage[] {
	const held = new Map(window?.messages.map((message) => [message.seq, message]));
	return messages.flatMap((message) => {
		const copy = held.get(message.seq);
		if (message.shownAs === "removed") return copy ? (removedOver(copy, message) ?? []) : [];
		if (message.receipt === undefined && message.deletedAtMs === undefined && copy?.receipt &&
			copy.id === message.id && copy.author === message.author && copy.conversation === message.conversation) {
			return [{ ...message, receipt: editedReceipt(copy, message.body) }];
		}
		return [message];
	});
}

/** `held` as the host says it was removed, when `removed` names it: the
 * same author's message by its client id, in the same thread, and not one
 * its author deleted, which they signed. It keeps its place and time, and
 * nothing of what it said. */
function removedOver(held: TeamMessage, removed: TeamMessage): TeamMessage | undefined {
	const same =
		held.author === removed.author && held.clientId === removed.clientId && held.threadRoot === removed.threadRoot;
	const deletedBySigner = held.deletedAtMs !== undefined && held.shownAs !== "removed";
	if (!same || deletedBySigner) return undefined;
	return {
		...removed,
		createdAtMs: held.createdAtMs,
		replies: held.replies,
		body: "",
		mentions: [],
		reactions: [],
		attachments: [],
	};
}

const withEntry = <K, V>(map: ReadonlyMap<K, V>, key: K, value: V): ReadonlyMap<K, V> =>
	new Map(map).set(key, value);

/** What this app's check found, kept where the view says it. A check that
 * found nothing clears nothing: most look at less than the whole. A record
 * that does not hold stays so until it is reset, and what the host shows
 * otherwise until a read of all of it (`answerOnto`) has it as it was. */
export function noteChecked(state: WorkspaceState, checked: TeamChecked | undefined): WorkspaceState {
	if (!checked) return state;
	const placeConflicts = withPlaceConflicts(state.placeConflicts, checked.placeConflicts ?? []);
	const memoryBroken = state.memoryBroken || checked.memoryBroken === true;
	const membershipConflict = state.membershipConflict || checked.membershipConflict === true;
	return memoryBroken === state.memoryBroken &&
		membershipConflict === state.membershipConflict &&
		placeConflicts === state.placeConflicts
		? state
		: { ...state, memoryBroken, membershipConflict, placeConflicts };
}

/** Whether `checked` is the first to find the host showing another
 * membership: who is in is read again then, since only the people answer
 * says what the host lost (K2's view on #1402). */
export function conflictBegan(before: WorkspaceState, checked: TeamChecked | undefined): boolean {
	return !before.membershipConflict && checked?.membershipConflict === true;
}

/** The person writes in a conversation the host tells of as another place. */
export function withWritingAnyway(state: WorkspaceState, conversation: ConversationId): WorkspaceState {
	return { ...state, placeConflicts: writingAnyway(state.placeConflicts, conversation) };
}

/** The reset of this app's record taken: what it read is read again. */
export function withMemoryReset(state: WorkspaceState): WorkspaceState {
	return { ...state, memoryBroken: false, stale: true };
}

/** What a query's answer adds to the workspace, with what its check found. */
export function withAnswer(
	state: WorkspaceState,
	answer: TeamAnswer,
	asked: Parameters<typeof answerOnto>[2],
): WorkspaceState {
	return answerOnto(noteChecked(state, "checked" in answer ? answer.checked : undefined), answer, asked);
}

function answerOnto(
	state: WorkspaceState,
	answer: TeamAnswer,
	asked:
		| { read: "conversations"; replace: boolean }
		| { read: "granted"; conversation?: ConversationId }
		| { read: "people" }
		/** Without `after`, the list from its start; with it, a further page. */
		| { read: "channel_members"; conversation: ConversationId; after?: PrincipalId }
		| { read: "timeline"; conversation: ConversationId; range: TeamRange }
		/** One held message read again (its reply count): replaced in place,
		 * the window's bounds untouched. */
		| { read: "refresh"; conversation: ConversationId }
		| { read: "thread"; conversation: ConversationId; root: number; range: TeamRange },
): WorkspaceState {
	switch (asked.read) {
		case "conversations": {
			if (answer.answer !== "conversations") return state;
			const listed = new Map(asked.replace ? [] : state.listed);
			for (const item of answer.items) listed.set(item.conversation.id, item);
			// A whole list says of every conversation how the host has it now.
			const placeConflicts = asked.replace
				? afterWholeList(state.placeConflicts, answer.checked?.placeConflicts ?? [])
				: state.placeConflicts;
			// So it does of the direct conversations Dure does not show.
			const unchecked = new Set(asked.replace ? [] : state.unchecked);
			for (const id of answer.unchecked ?? []) unchecked.add(id);
			return { ...state, listed, placeConflicts, unchecked };
		}
		case "granted":
			if (answer.answer !== "granted") return state;
			return asked.conversation === undefined
				? { ...state, granted: answer.actions }
				: { ...state, conversationGrants: withEntry(state.conversationGrants, asked.conversation, answer.actions) };
		case "people":
			return answer.answer === "people"
				? {
						...state,
						// Nobody is no one's answer but a host's that went back
						// before this app had read who is in: the names stay.
						people: answer.people.length
							? new Map(answer.people.map((person) => [person.id, person]))
							: state.people,
						membershipConflict: answer.checked?.membershipConflict ?? state.membershipConflict,
						// Each answer says how it is now.
						restored: answer.restored,
						peopleOutOfDate: answer.outOfDate,
						restoreEnded: answer.restored
							? undefined
							: state.restored
								? true
								: state.restoreEnded,
					}
				: state;
		case "channel_members": {
			if (answer.answer !== "channel_members") return state;
			const { conversation, after } = asked;
			// A further page joins the list it goes on from: one read from its
			// start meanwhile has its own end.
			if (after !== undefined && after !== state.moreMembers.get(conversation)) return state;
			// Someone who entered since may be on a page read later.
			const members =
				after === undefined
					? answer.members
					: [...new Set([...(state.members.get(conversation) ?? []), ...answer.members])];
			const moreMembers = new Map(state.moreMembers);
			if (answer.next === undefined) moreMembers.delete(conversation);
			else moreMembers.set(conversation, answer.next);
			return { ...state, members: withEntry(state.members, conversation, members), moreMembers };
		}
		case "timeline":
			return answer.answer === "messages"
				? {
						...state,
						timelines: withEntry(
							state.timelines,
							asked.conversation,
							withPage(state.timelines.get(asked.conversation), asked.range, answer),
						),
					}
				: state;
		case "refresh": {
			if (answer.answer !== "messages") return state;
			return answer.messages.reduce(
				(next, fresh) =>
					changeMessage(next, asked.conversation, fresh.seq, (held) => {
						if (fresh.shownAs !== "removed") return fresh;
						// A removal only where it names the copy, then with its
						// reply count, which the refresh is for.
						const removed = removedOver(held, fresh);
						return removed ? { ...removed, replies: fresh.replies } : held;
					}),
				state,
			);
		}
		case "thread": {
			if (answer.answer !== "messages") return state;
			const key = threadKey(asked.conversation, asked.root);
			return {
				...state,
				threads: withEntry(state.threads, key, withPage(state.threads.get(key), asked.range, answer)),
			};
		}
	}
}

/** `change` applied to every held copy of one message. */
function changeMessage(
	state: WorkspaceState,
	conversation: ConversationId,
	seq: number,
	change: (message: TeamMessage) => TeamMessage,
): WorkspaceState {
	const inWindow = (window: MessageWindow): MessageWindow =>
		window.messages.some((message) => message.seq === seq)
			? {
					...window,
					messages: window.messages.map((message) => (message.seq === seq ? change(message) : message)),
				}
			: window;
	const timeline = state.timelines.get(conversation);
	const threads = new Map(state.threads);
	for (const [key, window] of threads) {
		if (key.startsWith(`${conversation}\u0000`)) threads.set(key, inWindow(window));
	}
	return {
		...state,
		timelines: timeline ? withEntry(state.timelines, conversation, inWindow(timeline)) : state.timelines,
		threads,
	};
}

/** A direct conversation can have fewer unread messages than the distance
 * from its read mark. Keep the prefix the host excluded when replaying
 * events, without claiming the person has read it. */
function unreadOf(listed: Listed, before: Listed = listed): number {
	const { kind, lastSeq, purgedThrough = 0 } = listed.conversation;
	const excludedThrough = kind === "dm" ? before.conversation.lastSeq - before.unread : 0;
	return Math.max(0, lastSeq - Math.max(listed.lastReadSeq, purgedThrough, excludedThrough));
}

/** A message into a window, by seq: a held copy is replaced; a newer one
 * joins a window that reaches the newest message; any other is outside
 * what the window holds, and a later read brings it. So an event applied
 * twice, late or replayed, changes nothing more. */
function intoWindow(window: MessageWindow | undefined, message: TeamMessage): MessageWindow | undefined {
	if (!window) return undefined;
	const held = window.messages.findIndex((each) => each.seq === message.seq);
	if (held >= 0) {
		const messages = [...window.messages];
		messages[held] = { ...message, replies: Math.max(message.replies, window.messages[held].replies) };
		return { ...window, messages };
	}
	const newest = window.messages[window.messages.length - 1]?.seq ?? 0;
	if (window.atLatest && message.seq > newest) return { ...window, messages: [...window.messages, message] };
	return window;
}

/** A posted message: into its window, and into its conversation's counts
 * only when it is newer than the newest one the list knows of. A reply's
 * root count is not guessed here: `followUps` asks for the root again. */
function posted(state: WorkspaceState, message: TeamMessage): WorkspaceState {
	const { conversation } = message;
	let next = state;
	if (message.threadRoot === undefined) {
		const timeline = intoWindow(state.timelines.get(conversation), message);
		if (timeline) {
			// An agent's answer supersedes any quiet interim progress on this conversation.
			const cleared =
				message.author !== state.workspace.principal && timeline.progress !== undefined
					? (({ progress: _progress, ...rest }) => rest)(timeline)
					: timeline;
			next = { ...next, timelines: withEntry(next.timelines, conversation, cleared) };
		}
	} else {
		const key = threadKey(conversation, message.threadRoot);
		const thread = intoWindow(state.threads.get(key), message);
		if (thread) next = { ...next, threads: withEntry(next.threads, key, thread) };
	}
	const listed = next.listed.get(conversation);
	if (listed && message.seq > listed.conversation.lastSeq) {
		const viewer = state.workspace.principal;
		const own = message.author === viewer;
		// As the core keeps an author read: one's own message is read only
		// by someone who had read everything before it.
		const caughtUp = listed.lastReadSeq >= listed.conversation.lastSeq;
		const moved: Listed = {
			...listed,
			conversation: { ...listed.conversation, lastSeq: message.seq },
			lastReadSeq: own && caughtUp ? message.seq : listed.lastReadSeq,
			mentions: !own && message.mentions.includes(viewer) ? listed.mentions + 1 : listed.mentions,
		};
		next = { ...next, listed: withEntry(next.listed, conversation, { ...moved, unread: unreadOf(moved, listed) }) };
	}
	return next;
}

/** Keep the pending line until the page reports the outcome. Replaying a
 * deletion over that page must also preserve a confirmed retraction. */
function deletedDelivery(held: TeamMessage) {
	if (held.deletedAtMs !== undefined) return held.agentDelivery;
	if (deleteAfterRead(held)) return { previouslyTaken: true, retractionTaken: held.agentDelivery?.retractionTaken ?? false };
	return undefined;
}

function applyEvent(state: WorkspaceState, event: TeamEvent): WorkspaceState {
	switch (event.event) {
		case "conversation": {
			const held = state.listed.get(event.conversation.id);
			// Its name and visibility as they are now. Its newest message is
			// the posts' to move: a copy written when it was sent may already
			// count a post the same batch brings, and that post's counts would
			// be lost. One the list did not know is read again (`followUps`).
			const conversation = {
				...event.conversation,
				lastSeq: held?.conversation.lastSeq ?? 0,
				...(held?.conversation.purgedThrough ? { purgedThrough: held.conversation.purgedThrough } : {}),
			};
			const listed: Listed = held
				? { ...held, conversation }
				: { conversation, lastReadSeq: 0, unread: 0, mentions: 0 };
			return { ...state, listed: withEntry(state.listed, conversation.id, { ...listed, unread: unreadOf(listed) }) };
		}
		case "posted":
			return posted(state, event.message);
		case "edited":
		case "deleted":
			return changeMessage(state, event.message.conversation, event.message.seq, (held) =>
				event.message.shownAs === "removed"
					? (removedOver(held, event.message) ?? held)
					: {
							...event.message,
							receipt: event.event === "edited" ? event.message.receipt ?? editedReceipt(held, event.message.body) : undefined,
							agentDelivery: event.message.agentDelivery ?? (event.event === "edited" ? held.agentDelivery : deletedDelivery(held)),
							// Edits and deletes carry the message as it is now, but
							// its reply count is the latest read's.
							replies: held.replies,
						},
			);
		case "reacted":
			// Nothing is done to a removed message, reactions included.
			return changeMessage(state, event.conversation, event.seq, (held) =>
				held.shownAs === "removed" ? held : { ...held, reactions: event.reactions },
			);
		case "purged": {
			const keep = ({ missing, ...window }: MessageWindow): MessageWindow => ({
				...window,
				messages: window.messages.filter((message) => message.seq > event.through),
				...(missing !== undefined && missing > event.through ? { missing } : {}),
			});
			const timeline = state.timelines.get(event.conversation);
			const threads = new Map(state.threads);
			for (const [key, window] of threads) {
				if (key.startsWith(`${event.conversation}\u0000`)) threads.set(key, keep(window));
			}
			const listed = state.listed.get(event.conversation);
			const purgedListed: Listed | undefined = listed && {
				...listed,
				conversation: {
					...listed.conversation,
					purgedThrough: Math.max(listed.conversation.purgedThrough ?? 0, event.through),
				},
			};
			return {
				...state,
				listed: purgedListed
					? withEntry(state.listed, event.conversation, { ...purgedListed, unread: unreadOf(purgedListed) })
					: state.listed,
				timelines: timeline ? withEntry(state.timelines, event.conversation, keep(timeline)) : state.timelines,
				threads,
			};
		}
		case "entered":
		case "left": {
			// Whether the person still reads a conversation after entering or
			// leaving it is the host's to say: `followUps` reads the list again.
			const members = state.members.get(event.conversation);
			if (!members) return state;
			const next =
				event.event === "entered"
					? members.includes(event.principal)
						? members
						: [...members, event.principal]
					: members.filter((each) => each !== event.principal);
			return { ...state, members: withEntry(state.members, event.conversation, next) };
		}
		case "members":
			// The people are read again (`followUps`).
			return state;
		case "unknown":
			// A newer host's event: passed over, as the core does.
			return state;
	}
}

/** A read mark the host took. Read state is the person's own and the
 * watch does not carry it, so the counts move here; marks only move
 * forward, as at the host. */
export function withReadMark(
	state: WorkspaceState,
	conversation: ConversationId,
	seq: number,
): WorkspaceState {
	const listed = state.listed.get(conversation);
	if (!listed || seq <= listed.lastReadSeq) return state;
	const lastReadSeq = Math.min(seq, listed.conversation.lastSeq);
	const caughtUp = lastReadSeq >= listed.conversation.lastSeq;
	const marked: Listed = {
		...listed,
		lastReadSeq,
		// Which of the unread named the person is the host's to count;
		// read through to the newest, none are left.
		mentions: caughtUp ? 0 : listed.mentions,
	};
	return { ...state, listed: withEntry(state.listed, conversation, { ...marked, unread: unreadOf(marked) }) };
}

/** What the watch told, folded in. A gap means something was passed over:
 * what is held may be behind, so it is read again (`stale`). */
export function applyWatched(state: WorkspaceState, watched: TeamWatched): WorkspaceState {
	const next = replayEvents(noteChecked(state, watched.checked), watched.events);
	const told = (watched.missing ?? []).reduce(missingAt, next);
	const unnamed = new Set(watched.gap ? [] : state.unnamed);
	for (const principal of unnamedIn(state, watched.events)) unnamed.add(principal);
	return { ...told, stale: told.stale || watched.gap, unnamed };
}

/** A message that could not be checked, in the window it would have joined;
 * outside of it, a later read brings what is missing there. */
function missingAt(state: WorkspaceState, { conversation, thread, seq }: TeamMissing): WorkspaceState {
	const into = <K>(windows: ReadonlyMap<K, MessageWindow>, key: K) => {
		const window = windows.get(key);
		// Before the messages held, it is a page still to be read.
		const within = window?.atLatest && seq > (window.messages[0]?.seq ?? 0);
		return window && within ? withEntry(windows, key, withMissing(window, seq)) : windows;
	};
	return thread === undefined
		? { ...state, timelines: into(state.timelines, conversation) }
		: { ...state, threads: into(state.threads, threadKey(conversation, thread)) };
}

/** Events applied in order. Each applies the same however often it is
 * applied, so a read's answer and the events that came while it was asked
 * for agree whichever came first. */
export function replayEvents(state: WorkspaceState, events: readonly TeamEvent[]): WorkspaceState {
	return events.reduce(applyEvent, state);
}

/** What a batch of events leaves to read again (`followUps`). */
export interface FollowUps {
	conversations: boolean;
	people: boolean;
	roots: readonly { conversation: ConversationId; seq: number; threadRoot?: number }[];
}

/** Who an event says came in or wrote: the one who entered, the author of
 * a post, and the two of a direct conversation. */
function namedIn(event: TeamEvent): readonly PrincipalId[] {
	switch (event.event) {
		case "entered":
			return [event.principal];
		case "posted":
			return [event.message.author];
		case "conversation":
			return event.conversation.parties ?? [];
		default:
			return [];
	}
}

/** Who a batch of events says came in or wrote that the people held before
 * it don't name. `state` is what was held before them. */
function unnamedIn(state: WorkspaceState, events: readonly TeamEvent[]): Set<PrincipalId> {
	return new Set(events.flatMap(namedIn).filter((principal) => !state.people.has(principal)));
}

/** What a batch of events leaves for the store to read again, because no
 * event says it exactly: a root's reply count, after a reply; the
 * conversation list, after the person entered or left a conversation, one
 * it did not know appeared, or a newer version came, as the one it replaces
 * counts as unread no more; and the people, after who is in the
 * organization changed, or once an event names someone they don't and who
 * was not asked about yet. A personal workspace lets an agent in with its
 * first message to the person, and no event tells of that (#2958). `state`
 * is what was held before them. */
export function followUps(state: WorkspaceState, events: readonly TeamEvent[]): FollowUps {
	let conversations = false;
	const unasked = [...unnamedIn(state, events)].some((principal) => !state.unnamed.has(principal));
	const people = unasked || events.some((event) => event.event === "members");
	const roots = new Map<string, FollowUps["roots"][number]>();
	for (const event of events) {
		if ((event.event === "entered" || event.event === "left") && event.principal === state.workspace.principal) {
			conversations = true;
		}
		if (event.event === "conversation" && !state.listed.has(event.conversation.id)) conversations = true;
		// A watch carries neither receipts nor agent delivery facts. Read the
		// message in its own window, including a post about to join that window.
		if ((event.event === "posted" || event.event === "edited" || event.event === "deleted") &&
			event.message.author === state.workspace.principal) {
			const { conversation, seq, threadRoot } = event.message;
			const window = threadRoot === undefined
				? state.timelines.get(conversation)
				: state.threads.get(threadKey(conversation, threadRoot));
			if (window && (event.event === "posted" || window.messages.some((each) => each.seq === seq))) {
				roots.set(threadKey(conversation, seq), { conversation, seq, ...(threadRoot === undefined ? {} : { threadRoot }) });
			}
		}
		if (event.event === "posted" && event.message.replaces) conversations = true;
		if (event.event === "posted" && event.message.threadRoot !== undefined) {
			const { conversation, threadRoot } = event.message;
			const held = state.timelines.get(conversation)?.messages.some((each) => each.seq === threadRoot);
			if (held) roots.set(threadKey(conversation, threadRoot), { conversation, seq: threadRoot });
		}
	}
	return { conversations, people, roots: [...roots.values()] };
}

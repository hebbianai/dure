// One joined workspace as this client knows it: its conversations, the
// windows of messages it has read, and how far it has watched the host's
// log. Every change is a pure function of the state and what the host
// answered, so the store only sequences requests.
import type {
	TeamAnswer,
	TeamEvent,
	TeamMessagePage,
	TeamRange,
	TeamWatched,
} from "@/lib/team/client/contract";
import type { JoinedWorkspace } from "@/lib/team/client/teamClient";
import type {
	ConversationId,
	PrincipalId,
	TeamListedConversation,
	TeamMessage,
	TeamPrincipal,
} from "@/lib/team/teamModel";

/** Messages read from one conversation's top level or one thread, by seq. */
export interface MessageWindow {
	messages: readonly TeamMessage[];
	/** Older messages lie before the first one held. */
	older: boolean;
	/** The window reaches the newest message, so a new one joins it. */
	atLatest: boolean;
}

type Listed = Omit<TeamListedConversation, "granted">;

export interface WorkspaceState {
	workspace: JoinedWorkspace;
	/** What the host grants on the organization, once asked. */
	granted: readonly string[];
	people: ReadonlyMap<PrincipalId, TeamPrincipal>;
	listed: ReadonlyMap<ConversationId, Listed>;
	/** What the host grants in each conversation shown so far. */
	conversationGrants: ReadonlyMap<ConversationId, readonly string[]>;
	members: ReadonlyMap<ConversationId, readonly PrincipalId[]>;
	timelines: ReadonlyMap<ConversationId, MessageWindow>;
	/** Keyed by `threadKey`. */
	threads: ReadonlyMap<string, MessageWindow>;
	/** The log entry watched up to. */
	cursor: number;
	/** A watch gap: what is held may be behind, so read it all again. */
	stale: boolean;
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
		timelines: new Map(),
		threads: new Map(),
		cursor: 0,
		stale: false,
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
	page: TeamMessagePage,
): MessageWindow {
	if (range === "latest" || !window) {
		return { messages: [...page.messages].sort(bySeq), older: range === "latest" ? page.more : true, atLatest: true };
	}
	const messages = mergeMessages(window.messages, page.messages);
	return "before" in range
		? { ...window, messages, older: page.more }
		: { ...window, messages, atLatest: !page.more };
}

const withEntry = <K, V>(map: ReadonlyMap<K, V>, key: K, value: V): ReadonlyMap<K, V> =>
	new Map(map).set(key, value);

/** What a query's answer adds to the workspace. */
export function withAnswer(
	state: WorkspaceState,
	answer: TeamAnswer,
	asked:
		| { read: "conversations"; replace: boolean }
		| { read: "granted"; conversation?: ConversationId }
		| { read: "people" }
		| { read: "members"; conversation: ConversationId }
		| { read: "timeline"; conversation: ConversationId; range: TeamRange }
		| { read: "thread"; conversation: ConversationId; root: number; range: TeamRange },
): WorkspaceState {
	switch (asked.read) {
		case "conversations": {
			if (answer.answer !== "conversations") return state;
			const listed = new Map(asked.replace ? [] : state.listed);
			for (const item of answer.items) listed.set(item.conversation.id, item);
			return { ...state, listed };
		}
		case "granted":
			if (answer.answer !== "granted") return state;
			return asked.conversation === undefined
				? { ...state, granted: answer.actions }
				: { ...state, conversationGrants: withEntry(state.conversationGrants, asked.conversation, answer.actions) };
		case "people":
			return answer.answer === "people"
				? { ...state, people: new Map(answer.people.map((person) => [person.id, person])) }
				: state;
		case "members":
			return answer.answer === "members"
				? { ...state, members: withEntry(state.members, asked.conversation, answer.members) }
				: state;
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

/** A new message joins the window it belongs to, when that window reaches
 * the newest message; the conversation's counts move with it. */
function posted(state: WorkspaceState, message: TeamMessage): WorkspaceState {
	const { conversation } = message;
	const known = (window: MessageWindow | undefined) =>
		window?.messages.some((each) => each.seq === message.seq) ?? false;
	const join = (window: MessageWindow | undefined) =>
		window?.atLatest && !known(window)
			? { ...window, messages: [...window.messages, message].sort(bySeq) }
			: window;
	let next = state;
	if (message.threadRoot === undefined) {
		const timeline = join(state.timelines.get(conversation));
		if (timeline) next = { ...next, timelines: withEntry(next.timelines, conversation, timeline) };
	} else {
		const key = threadKey(conversation, message.threadRoot);
		const wasNew = !known(state.threads.get(key));
		const thread = join(state.threads.get(key));
		if (thread) next = { ...next, threads: withEntry(next.threads, key, thread) };
		if (wasNew) next = changeMessage(next, conversation, message.threadRoot, (root) => ({ ...root, replies: root.replies + 1 }));
	}
	const listed = next.listed.get(conversation);
	if (listed && message.seq > listed.conversation.lastSeq) {
		const viewer = state.workspace.principal;
		const own = message.author === viewer;
		next = {
			...next,
			listed: withEntry(next.listed, conversation, {
				...listed,
				conversation: { ...listed.conversation, lastSeq: message.seq },
				// One's own message is read by writing it.
				lastReadSeq: own ? message.seq : listed.lastReadSeq,
				unread: own ? 0 : listed.unread + 1,
				mentions: !own && message.mentions.includes(viewer) ? listed.mentions + 1 : listed.mentions,
			}),
		};
	}
	return next;
}

function applyEvent(state: WorkspaceState, event: TeamEvent): WorkspaceState {
	switch (event.event) {
		case "conversation": {
			const { conversation } = event;
			const held = state.listed.get(conversation.id);
			const listed: Listed = held
				? { ...held, conversation }
				: { conversation, lastReadSeq: 0, unread: conversation.lastSeq, mentions: 0 };
			return { ...state, listed: withEntry(state.listed, conversation.id, listed) };
		}
		case "posted":
			return posted(state, event.message);
		case "edited":
		case "deleted":
			return changeMessage(state, event.message.conversation, event.message.seq, (held) => ({
				...event.message,
				// A copy that came without its reply count keeps the one held.
				replies: Math.max(held.replies, event.message.replies),
			}));
		case "reacted":
			return changeMessage(state, event.conversation, event.seq, (held) => ({
				...held,
				reactions: event.reactions,
			}));
		case "purged": {
			const keep = (window: MessageWindow): MessageWindow => ({
				...window,
				messages: window.messages.filter((message) => message.seq > event.through),
			});
			const timeline = state.timelines.get(event.conversation);
			const threads = new Map(state.threads);
			for (const [key, window] of threads) {
				if (key.startsWith(`${event.conversation}\u0000`)) threads.set(key, keep(window));
			}
			return {
				...state,
				timelines: timeline ? withEntry(state.timelines, event.conversation, keep(timeline)) : state.timelines,
				threads,
			};
		}
		case "entered":
		case "left": {
			if (event.event === "left" && event.principal === state.workspace.principal) {
				// The person left, or was taken out: the conversation is gone
				// from what they read.
				const listed = new Map(state.listed);
				listed.delete(event.conversation);
				const timelines = new Map(state.timelines);
				timelines.delete(event.conversation);
				return { ...state, listed, timelines };
			}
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
	return {
		...state,
		listed: withEntry(state.listed, conversation, {
			...listed,
			lastReadSeq,
			unread: listed.conversation.lastSeq - lastReadSeq,
			// Which of the unread named the person is the host's to count;
			// read through to the newest, none are left.
			mentions: caughtUp ? 0 : listed.mentions,
		}),
	};
}

/** What the watch told, folded in. A gap means entries were passed over:
 * everything held may be behind, so it is read again (`stale`). */
export function applyWatched(state: WorkspaceState, watched: TeamWatched): WorkspaceState {
	let next = state;
	for (const { seq, event } of watched.events) {
		if (seq > next.cursor) next = applyEvent(next, event);
	}
	return { ...next, cursor: Math.max(next.cursor, watched.next), stale: next.stale || watched.gap };
}

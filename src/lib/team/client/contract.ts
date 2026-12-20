// The team contract as this client speaks it: the queries and commands it
// sends a host, and what a host answers. The forms are the core's serde
// forms (`crates/dure-app/team`, `host/query.rs`, `host/command.rs`,
// `host/watch.rs`), whose golden documents are `testdata/wire-v1.json`.
// What comes back is read here, once, at the boundary: a document this
// build cannot read becomes a refusal, a variant it does not know becomes
// the contract's own unknown, and nothing here throws.
import type { FoundPlaceConflict } from "@/lib/team/client/placeConflicts";
import type {
	ConversationId,
	OrganizationId,
	PrincipalId,
	TeamAnswers,
	TeamAsk,
	TeamAttachment,
	TeamConversation,
	TeamListedConversation,
	TeamLostChange,
	TeamMessage,
	TeamCannot,
	TeamNamed,
	TeamNotDelivered,
	TeamOwnAgain,
	TeamOwnChange,
	TeamNotice,
	TeamNotificationPref,
	TeamParty,
	TeamPrincipal,
	TeamRecentConversation,
	TeamRestored,
	TeamRole,
	TeamSignedAgain,
	TeamReaction,
} from "@/lib/team/teamModel";

/** Which messages of a conversation or thread: the newest, or the ones
 * just before or after a sequence number. */
export type TeamRange = "latest" | { before: number } | { after: number };

/** A place in the list of newest conversations. */
export interface TeamRecentPlace {
	atMs: number;
	conversation: ConversationId;
}

/** What a resource is, as the policy names it. */
interface TeamResourceRef {
	scope: { in: "organization"; id: OrganizationId };
	kind: "organization" | "conversation";
	id: string;
}

export type TeamQuery =
	| { read: "conversations"; after?: ConversationId; limit: number }
	/** The conversations with the newest messages, newest first. A host
	 * offers it with `conversations.recent.v1`. */
	| { read: "recent"; kinds: readonly TeamConversation["kind"][]; after?: TeamRecentPlace; limit: number }
	| { read: "timeline"; conversation: ConversationId; range: TeamRange; limit: number }
	| {
			read: "thread";
			conversation: ConversationId;
			root: number;
			range: TeamRange;
			limit: number;
	  }
	/** A conversation's messages, top-level ones and replies alike, in
	 * their order. A host offers it with `messages.read.v1`; one that does
	 * not refuses it as `feature_missing`. */
	| { read: "messages"; conversation: ConversationId; range: TeamRange; limit: number }
	| { read: "granted"; resource: TeamResourceRef }
	/** Who is in a conversation, in principal id order after `after`: the
	 * host's word, asked only by whoever may read it. */
	| { read: "channel_members"; conversation: ConversationId; after?: PrincipalId; limit: number }
	// Not a read of the host: who is in the organization comes from the
	// membership log the device client followed.
	| { read: "people" };

export type TeamCommand =
	| {
			do: "create_channel";
			name: string;
			visibility: TeamConversation["visibility"];
			clientId: string;
	  }
	| { do: "open_dm"; with: PrincipalId; via: ConversationId }
	| {
			do: "post";
			conversation: ConversationId;
			thread?: number;
			body: string;
			mentions: readonly PrincipalId[];
			clientId: string;
			/** For a reply: the root the window shows it under. */
			target?: TeamTarget;
	  }
	| {
			do: "edit";
			conversation: ConversationId;
			seq: number;
			body: string;
			target: TeamTarget;
			/** The root of the thread it is in, when it is a reply. */
			thread?: number;
	  }
	| { do: "delete"; conversation: ConversationId; seq: number; target: TeamTarget; thread?: number }
	| { do: "react"; conversation: ConversationId; seq: number; emoji: string; on: boolean }
	| { do: "mark_read"; conversation: ConversationId; seq: number }
	/** Brings one of this backend's agents, by its id here, into a personal
	 * workspace: the host answers with its principal there. */
	| { do: "register_agent"; agent: string; managers: readonly PrincipalId[] }
	/** Puts an agent that is in the workspace into a channel. */
	| { do: "seat_agent"; conversation: ConversationId; agent: PrincipalId; withManagers: boolean };

/** The message the window shows, by what its author signed: the host's
 * number only says where to look. The device client takes it apart from
 * the core's command. */
interface TeamTarget {
	author: PrincipalId;
	clientId: string;
}

/** One thing a watcher is told, after the log entry `seq`. */
export type TeamEvent =
	| { event: "conversation"; conversation: TeamConversation }
	| { event: "posted" | "edited" | "deleted"; message: TeamMessage }
	| {
			event: "reacted";
			conversation: ConversationId;
			seq: number;
			reactions: readonly TeamReaction[];
	  }
	| { event: "purged"; conversation: ConversationId; through: number }
	| { event: "entered" | "left"; conversation: ConversationId; principal: PrincipalId }
	/** Who is in the organization changed, not how: that is read from the
	 * log the device client follows (the `people` query). */
	| { event: "members" }
	| { event: "unknown" };

/** What a watch tells the view. The host's cursor stays with the device
 * client (D0 9.3), so this carries no position to watch from. */
export interface TeamWatched {
	/** The watch passed something over: read again whatever is shown. */
	gap: boolean;
	events: readonly TeamEvent[];
	/** Where messages could not be checked and are not among the events. */
	missing?: readonly TeamMissing[];
	/** What this app checked and would not show. */
	checked?: TeamChecked;
	/** The watch ended because this device's person was removed: the
	 * workspace is gone here. */
	removed?: true;
}

/** What this app found when it checked what a host sent: the view says it
 * plainly, and shows nothing it could not check as signed. */
export interface TeamChecked {
	/** How many it would not show. */
	dropped?: number;
	/** The host shows another membership than the log this app follows.
	 * `false` only where the log was read to its end without that; most
	 * reads need nothing of it, and say nothing. */
	membershipConflict?: boolean;
	/** The conversations the host tells of as another place than this app
	 * holds them as: their kind, who may read them or who they are between. */
	placeConflicts?: readonly FoundPlaceConflict[];
	/** This app's own record of what it checked does not hold. */
	memoryBroken?: boolean;
}

/** The newest message not shown at one place, since the check let nothing
 * of it show. */
export interface TeamMissing {
	conversation: ConversationId;
	thread?: number;
	seq: number;
}

export interface TeamMessagePage {
	/** Oldest first. */
	messages: readonly TeamMessage[];
	/** More lie beyond this page, in the direction asked. */
	more: boolean;
	/** The number of the newest message of the page that could not be
	 * checked, and is not shown. */
	missing?: number;
	checked?: TeamChecked;
}

export type TeamAnswer =
	| {
			answer: "conversations";
			items: readonly Omit<TeamListedConversation, "granted" | "key">[];
			next?: ConversationId;
			checked?: TeamChecked;
			/** Direct conversations the app has no ground for that hold
			 * messages of which none verified: not among the items (D0 8.3). */
			unchecked?: readonly ConversationId[];
			/** Direct conversations without a ground the app did not read
			 * this time: a later list read does. */
			unasked?: number;
	  }
	/** A page of the newest conversations; `next` while more may follow. */
	| { answer: "recent"; items: readonly TeamRecentConversation[]; next?: TeamRecentPlace }
	| ({ answer: "messages" } & TeamMessagePage)
	| { answer: "granted"; actions: readonly string[] }
	| {
			answer: "people";
			people: readonly TeamPrincipal[];
			checked?: TeamChecked;
			restored?: TeamRestored;
			/** `people` come from the log this app kept while the host is
			 * behind: for display only, and maybe out of date. */
			outOfDate?: true;
	  }
	/** A page of who is in a conversation; `next` while more may follow. */
	| { answer: "channel_members"; members: readonly PrincipalId[]; next?: PrincipalId }
	| { answer: "unknown" };

export type TeamReply =
	| { reply: "done" }
	| { reply: "conversation"; id: ConversationId }
	| { reply: "posted"; seq: number; notDelivered: readonly TeamNotDelivered[] }
	| { reply: "agent"; principal: PrincipalId }
	| { reply: "unknown" };

/** A host's refusal, as the notice the view says it with. */
export interface TeamRefused {
	refused: TeamNotice;
}

// --- reading what a host sends --------------------------------------------

type Document = Record<string, unknown>;

const record = (value: unknown): Document | undefined =>
	typeof value === "object" && value !== null && !Array.isArray(value)
		? (value as Document)
		: undefined;
const text = (value: unknown): value is string => typeof value === "string";
const count = (value: unknown): value is number =>
	typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
const moment = (value: unknown): value is number =>
	typeof value === "number" && Number.isSafeInteger(value);
const texts = (value: unknown): readonly string[] | undefined =>
	Array.isArray(value) && value.every(text) ? value : undefined;
/** Each item `read` can read; an item it cannot is left out. */
const each = <T>(value: unknown, read: (item: unknown) => T | undefined): T[] =>
	Array.isArray(value) ? value.flatMap((item) => read(item) ?? []) : [];

const UNREADABLE: TeamRefused = { refused: { reason: "unreadable" } };

function readConversation(value: unknown): TeamConversation | undefined {
	const doc = record(value);
	if (!doc || !text(doc.id) || !count(doc.lastSeq)) return undefined;
	if (doc.kind !== "channel" && doc.kind !== "dm") return undefined;
	const parties = texts(doc.parties);
	return {
		id: doc.id,
		kind: doc.kind,
		// Anything but "open" is read as the narrower "private".
		visibility: doc.visibility === "open" ? "open" : "private",
		...(text(doc.name) ? { name: doc.name } : {}),
		...(parties?.length === 2 ? { parties: [parties[0], parties[1]] as const } : {}),
		lastSeq: doc.lastSeq,
		...(count(doc.purgedThrough) && doc.purgedThrough > 0 ? { purgedThrough: doc.purgedThrough } : {}),
	};
}

function readReaction(value: unknown): TeamReaction | undefined {
	const doc = record(value);
	const by = texts(doc?.by);
	return doc && text(doc.emoji) && by ? { emoji: doc.emoji, by } : undefined;
}

function readAttachment(value: unknown): TeamAttachment | undefined {
	const doc = record(value);
	if (!doc || !text(doc.id) || !text(doc.name) || !text(doc.mediaType) || !count(doc.bytes))
		return undefined;
	return {
		id: doc.id,
		name: doc.name,
		mediaType: doc.mediaType,
		bytes: doc.bytes,
		sha256: text(doc.sha256) ? doc.sha256 : "",
	};
}

/** What the core calls `limit` the view calls `reason`: the one table of
 * reasons says both. */
function readNotDelivered(value: unknown): TeamNotDelivered | undefined {
	const doc = record(value);
	if (!doc || !text(doc.agent) || !text(doc.limit)) return undefined;
	return {
		agent: doc.agent,
		reason: doc.limit,
		...(moment(doc.untilMs) ? { untilMs: doc.untilMs } : {}),
	};
}

const ASK_STATES: ReadonlySet<string> = new Set(["open", "answered", "withdrawn", "passed"]);

function readAsk(value: unknown): TeamAsk | undefined {
	const doc = record(value);
	if (!doc) return undefined;
	return {
		...(doc.response === undefined ? {} : { response: doc.response }),
		state: text(doc.state) && ASK_STATES.has(doc.state) ? (doc.state as TeamAsk["state"]) : "unknown",
		...(count(doc.settledBy) ? { settledBy: doc.settledBy } : {}),
		...(moment(doc.settledAtMs) ? { settledAtMs: doc.settledAtMs } : {}),
		...(text(doc.otherwise) ? { otherwise: doc.otherwise } : {}),
		...(moment(doc.byMs) ? { byMs: doc.byMs } : {}),
	};
}

function readAnswers(value: unknown): TeamAnswers | undefined {
	const doc = record(value);
	if (!doc || !count(doc.seq)) return undefined;
	return { seq: doc.seq, ...(doc.value === undefined ? {} : { value: doc.value }) };
}

function readMessage(value: unknown): TeamMessage | undefined {
	const doc = record(value);
	if (
		!doc ||
		!text(doc.id) ||
		!text(doc.conversation) ||
		!count(doc.seq) ||
		!text(doc.author) ||
		!text(doc.body) ||
		!moment(doc.createdAtMs)
	)
		return undefined;
	const onBehalfOf = texts(doc.onBehalfOf) ?? [];
	const reactions = each(doc.reactions, readReaction);
	const attachments = each(doc.attachments, readAttachment);
	const notDelivered = each(doc.notDelivered, readNotDelivered);
	const ask = readAsk(doc.ask);
	const answers = readAnswers(doc.answers);
	return {
		id: doc.id,
		conversation: doc.conversation,
		seq: doc.seq,
		...(count(doc.threadRoot) ? { threadRoot: doc.threadRoot } : {}),
		author: doc.author,
		...(onBehalfOf.length ? { onBehalfOf } : {}),
		body: doc.body,
		mentions: texts(doc.mentions) ?? [],
		clientId: text(doc.clientId) ? doc.clientId : "",
		createdAtMs: doc.createdAtMs,
		...(moment(doc.editedAtMs) ? { editedAtMs: doc.editedAtMs } : {}),
		...(moment(doc.deletedAtMs) ? { deletedAtMs: doc.deletedAtMs } : {}),
		replies: count(doc.replies) ? doc.replies : 0,
		...(reactions.length ? { reactions } : {}),
		...(attachments.length ? { attachments } : {}),
		...(notDelivered.length ? { notDelivered } : {}),
		...(ask ? { ask } : {}),
		...(answers ? { answers } : {}),
	};
}

function readParty(value: unknown): TeamParty | undefined {
	const doc = record(value);
	if (!doc || !text(doc.principal)) return undefined;
	return {
		principal: doc.principal,
		kind: doc.kind === "person" || doc.kind === "agent" ? doc.kind : "unknown",
		...(text(doc.agentId) ? { agentId: doc.agentId } : {}),
		...(text(doc.name) ? { name: doc.name } : {}),
		...(typeof doc.here === "boolean" ? { here: doc.here } : {}),
	};
}

/** A row of the newest conversations; none for a kind this build does not
 * know, which it could not show. */
function readRecent(value: unknown): TeamRecentConversation | undefined {
	const doc = record(value);
	const newest = record(doc?.newest);
	if (!doc || !text(doc.conversation) || (doc.kind !== "channel" && doc.kind !== "dm")) return undefined;
	if (!newest || !count(newest.seq) || !moment(newest.atMs) || !text(newest.author)) return undefined;
	return {
		conversation: doc.conversation,
		kind: doc.kind,
		with: each(doc.with, readParty),
		newest: {
			seq: newest.seq,
			atMs: newest.atMs,
			author: newest.author,
			text: text(newest.text) ? newest.text : "",
			files: count(newest.files) ? newest.files : 0,
		},
		unread: count(doc.unread) ? doc.unread : 0,
		lastReadSeq: count(doc.lastReadSeq) ? doc.lastReadSeq : 0,
		...(count(doc.asking) ? { asking: doc.asking } : {}),
	};
}

function readRecentPlace(value: unknown): TeamRecentPlace | undefined {
	const doc = record(value);
	return doc && moment(doc.atMs) && text(doc.conversation)
		? { atMs: doc.atMs, conversation: doc.conversation }
		: undefined;
}

const LEVELS: ReadonlySet<string> = new Set(["all", "mentions", "none"]);

/** What the reader chose for a conversation. A level this build has no word
 * for was still chosen by someone, so it reads as `unknown`, never as all. */
function readNotificationPref(value: unknown): TeamNotificationPref | undefined {
	const doc = record(value);
	if (!doc) return undefined;
	const level = text(doc.level) && LEVELS.has(doc.level) ? (doc.level as TeamNotificationPref["level"]) : "unknown";
	return { level, ...(moment(doc.mutedUntilMs) ? { mutedUntilMs: doc.mutedUntilMs } : {}) };
}

function readListed(value: unknown): Omit<TeamListedConversation, "granted" | "key"> | undefined {
	const doc = record(value);
	const conversation = readConversation(doc?.conversation);
	if (!doc || !conversation) return undefined;
	const lastReadSeq = count(doc.lastReadSeq) ? doc.lastReadSeq : 0;
	const notifications = readNotificationPref(doc.notifications);
	return {
		conversation,
		lastReadSeq,
		unread: count(doc.unread) ? doc.unread : Math.max(0, conversation.lastSeq - lastReadSeq),
		mentions: count(doc.mentions) ? doc.mentions : 0,
		...(notifications ? { notifications } : {}),
	};
}

function readEvent(value: unknown): TeamEvent {
	const doc = record(value);
	switch (doc?.event) {
		case "conversation": {
			const conversation = readConversation(doc);
			return conversation ? { event: "conversation", conversation } : { event: "unknown" };
		}
		case "posted":
		case "edited":
		case "deleted": {
			const message = readMessage(doc);
			return message ? { event: doc.event, message } : { event: "unknown" };
		}
		case "reacted":
			return text(doc.conversation) && count(doc.seq)
				? {
						event: "reacted",
						conversation: doc.conversation,
						seq: doc.seq,
						reactions: each(doc.reactions, readReaction),
					}
				: { event: "unknown" };
		case "purged":
			return text(doc.conversation) && count(doc.through)
				? { event: "purged", conversation: doc.conversation, through: doc.through }
				: { event: "unknown" };
		case "entered":
		case "left":
			return text(doc.conversation) && text(doc.principal)
				? { event: doc.event, conversation: doc.conversation, principal: doc.principal }
				: { event: "unknown" };
		case "members":
			return { event: "members" };
		default:
			return { event: "unknown" };
	}
}

/** A refusal as the view's notice: the core's tag, with its reason where
 * the tag alone does not say it. */
function readRefusal(value: unknown): TeamRefused | undefined {
	const doc = record(value);
	if (!doc || !text(doc.refused)) return undefined;
	const why = doc.why;
	if (doc.refused === "limited") {
		const limit = record(why);
		return {
			refused: {
				reason: limit && text(limit.limit) ? limit.limit : "limited",
				...(limit && moment(limit.untilMs) ? { untilMs: limit.untilMs } : {}),
			},
		};
	}
	if (text(why) && doc.refused.startsWith("invalid_"))
		return { refused: { reason: `${doc.refused}.${why}` } };
	const retryAfterMs = record(why)?.retryAfterMs;
	if (doc.refused === "busy" && count(retryAfterMs)) return { refused: { reason: "busy", retryAfterMs } };
	return { refused: { reason: doc.refused } };
}

/** What a host answered a command with. */
function readReply(value: unknown): TeamReply | TeamRefused {
	const refused = readRefusal(value);
	if (refused) return refused;
	const doc = record(value);
	switch (doc?.reply) {
		case "done":
			return { reply: "done" };
		case "conversation":
			return text(doc.id) ? { reply: "conversation", id: doc.id } : UNREADABLE;
		case "posted":
			return count(doc.seq)
				? { reply: "posted", seq: doc.seq, notDelivered: each(doc.notDelivered, readNotDelivered) }
				: UNREADABLE;
		case "agent":
			return text(doc.principal) ? { reply: "agent", principal: doc.principal } : UNREADABLE;
		case undefined:
			return UNREADABLE;
		default:
			return { reply: "unknown" };
	}
}

// --- reading what the device client hands over ----------------------------
// The device client (src-tauri/src/team/commands.rs) checks what a host sends
// and hands over its own typed forms: a read with how it was checked, a
// reply, a watch's news, and an error by its code. These read them.

/** What this app found on what a host sent, when anything. `placeConflicts`
 * are the conversations concerned, which each form names its own way. */
function readChecked(doc: Document, placeConflicts: readonly FoundPlaceConflict[]): TeamChecked | undefined {
	const checked: TeamChecked = {
		...(count(doc.dropped) && doc.dropped > 0 ? { dropped: doc.dropped } : {}),
		...(doc.membershipConflict === true ? { membershipConflict: true } : {}),
		...(placeConflicts.length ? { placeConflicts } : {}),
		...(doc.memoryBroken === true ? { memoryBroken: true } : {}),
	};
	return Object.keys(checked).length ? checked : undefined;
}

/** A conversation in conflict. How the host tells of it is only compared
 * with how it told of it before, so it is kept as one text. */
function readConflicting(value: unknown): FoundPlaceConflict | undefined {
	const doc = record(value);
	if (!doc || !text(doc.id)) return undefined;
	const told = record(doc.told);
	return { id: doc.id, ...(told ? { told: JSON.stringify([told.kind, told.visibility, told.parties]) } : {}) };
}

/** Where messages of a watch batch were not shown. */
function readMissing(value: unknown): TeamMissing | undefined {
	const doc = record(value);
	if (!doc || !text(doc.conversation) || !count(doc.seq)) return undefined;
	return { conversation: doc.conversation, seq: doc.seq, ...(count(doc.thread) ? { thread: doc.thread } : {}) };
}

/** A checked message: the core's form with how this app checked it. One
 * the host says was removed keeps nothing of what it said. */
function readShownMessage(value: unknown): TeamMessage | undefined {
	const message = readMessage(value);
	const shownAs = record(value)?.shownAs;
	if (!message) return undefined;
	if (shownAs === "removed")
		return {
			...message,
			body: "",
			mentions: [],
			reactions: [],
			attachments: [],
			ask: undefined,
			answers: undefined,
			shownAs,
		};
	return shownAs === "signed" || shownAs === "agent" ? { ...message, shownAs } : undefined;
}

/** A device client's read (`{ read: { answer, with }, keyUse }`). */
export function readShown(value: unknown): TeamAnswer | TeamRefused {
	return readAnswer(record(value)?.read, readShownMessage);
}

/** How a host's own message is shown where nobody signs: by whom it is
 * from, as the host says (`TeamMessage.shownAs`). */
export type TeamMark = (message: TeamMessage) => "local" | "agent";

/** A host's own answer (`{ answer, with }`), as a personal workspace's host
 * gives it: nothing in it is signed, so each message is shown as `mark`
 * says. */
export function readHostAnswer(value: unknown, mark: TeamMark): TeamAnswer | TeamRefused {
	return readAnswer(value, (item) => readMarked(item, mark));
}

function readMarked(value: unknown, mark: TeamMark): TeamMessage | undefined {
	const message = readMessage(value);
	return message && { ...message, shownAs: mark(message) };
}

/** A host's refusal in its own form (`{ refused, why }`), as the view's. */
export function readHostRefusal(value: unknown): TeamRefused {
	return readRefusal(value) ?? UNREADABLE;
}

/** A host's own reply (`{ reply, ... }`), or its refusal. */
export function readHostReply(value: unknown): TeamReply | TeamRefused {
	return readReply(value);
}

function readAnswer(
	value: unknown,
	readOne: (item: unknown) => TeamMessage | undefined,
): TeamAnswer | TeamRefused {
	const doc = record(value);
	const body = record(doc?.with);
	switch (doc?.answer) {
		case "conversations": {
			if (!body) return UNREADABLE;
			const checked = readChecked(body, each(body.conflicting, readConflicting));
			const unchecked = each(body.unchecked, (id) => (text(id) ? id : undefined));
			return {
				answer: "conversations",
				items: each(body.items, readListed),
				...(text(body.next) ? { next: body.next } : {}),
				...(checked ? { checked } : {}),
				...(unchecked.length ? { unchecked } : {}),
				...(count(body.unasked) && body.unasked > 0 ? { unasked: body.unasked } : {}),
			};
		}
		case "recent": {
			if (!body) return UNREADABLE;
			const next = readRecentPlace(body.next);
			return { answer: "recent", items: each(body.items, readRecent), ...(next ? { next } : {}) };
		}
		case "messages": {
			if (!body) return UNREADABLE;
			// A page is of one conversation, the place it was checked in.
			const place = record(body.place)?.id;
			const checked = readChecked(body, body.placeConflict === true && text(place) ? [{ id: place }] : []);
			return {
				answer: "messages",
				// A message that did not come checked is not shown.
				messages: each(body.messages, readOne),
				more: body.more === true,
				...(count(body.missing) ? { missing: body.missing } : {}),
				...(checked ? { checked } : {}),
			};
		}
		case "granted":
			return { answer: "granted", actions: texts(doc?.with) ?? [] };
		case "channel_members":
			if (!body) return UNREADABLE;
			return {
				answer: "channel_members",
				// Each by their principal: the roles of their rows there are
				// not shown.
				members: each(body.members, (item) => {
					const principal = record(item)?.principal;
					return text(principal) ? principal : undefined;
				}),
				...(text(body.next) ? { next: body.next } : {}),
			};
		default:
			return UNREADABLE;
	}
}

/** A device client's reply (`{ reply, keyUse }`): the core's reply. */
export function readReplied(value: unknown): TeamReply | TeamRefused {
	return readReply(record(value)?.reply);
}

const ROLES: ReadonlyMap<string, TeamRole> = new Map([
	["organization.owner", "owner"],
	["organization.member", "member"],
	["organization.viewer", "viewer"],
]);

/** People as the device client reads them from the log it followed, with
 * their roles there, and whoever is gone: what they wrote still names them. */
export function readPeople(value: unknown): Extract<TeamAnswer, { answer: "people" }> {
	const doc = record(value);
	const restored = readRestored(doc?.restored);
	return {
		answer: "people",
		people: each(doc?.people, readPerson),
		...(typeof doc?.membershipConflict === "boolean"
			? { checked: { membershipConflict: doc.membershipConflict } }
			: {}),
		...(restored ? { restored } : {}),
		...(doc?.outOfDate === true ? { outOfDate: true as const } : {}),
	};
}

const LOST_KINDS = new Set(["removal", "admission", "leave"]);
const LOST_ACTIONS = new Set(["remove", "invite"]);

/** What a people answer tells of a host that went back; nothing where it
 * tells nothing this build reads. */
function readRestored(value: unknown): TeamRestored | undefined {
	const doc = record(value);
	if (!doc) return undefined;
	const own = readOwn(doc.own);
	const restored: TeamRestored = {
		lost: each(doc.lost, readLost),
		...(doc.cannotTell === true ? { cannotTell: true as const } : {}),
		...(doc.sending === true ? { sending: true as const } : {}),
		...(doc.setAsideRefused === true ? { setAsideRefused: true as const } : {}),
		...(own ? { own } : {}),
		...(doc.noOwnerLeft === true ? { noOwnerLeft: true as const } : {}),
	};
	const tells =
		restored.lost.length > 0 ||
		restored.cannotTell ||
		restored.sending ||
		restored.setAsideRefused ||
		restored.own ||
		restored.noOwnerLeft;
	return tells ? restored : undefined;
}

function readLost(item: unknown): TeamLostChange | undefined {
	const doc = record(item);
	const person = readNamed(doc?.person);
	if (!doc || !person || !text(doc.kind) || !LOST_KINDS.has(doc.kind)) return undefined;
	const by = readNamed(doc.by);
	// Only a leave is its own person's: a removal or an admission says who.
	if (!by && doc.kind !== "leave") return undefined;
	return {
		kind: doc.kind as TeamLostChange["kind"],
		person,
		...(by ? { by } : {}),
		...(text(doc.action) && LOST_ACTIONS.has(doc.action)
			? { action: doc.action as NonNullable<TeamLostChange["action"]> }
			: {}),
	};
}

const filled = (value: unknown): value is string => text(value) && value.length > 0;

const CANNOT = new Set(["seenGone", "taken", "usedThere", "handleTaken", "ownerUnbound", "notAllowed", "unknownRole"]);
const UNSIGNED = new Set(["unread", "notAnOwner", "nothing"]);

/** What the person may sign again of their own changes; nothing this build
 * doesn't read. A change it can't read is not listed. */
function readOwn(value: unknown): TeamOwnAgain | undefined {
	const doc = record(value);
	switch (doc?.state) {
		case "sign": {
			const changes = each(doc.changes, readOwnChange);
			const cannot = each(doc.cannot, (item): TeamCannot | undefined => {
				const one = record(item);
				const change = readOwnChange(one?.change, true);
				return change && text(one?.why) && CANNOT.has(one.why)
					? { change, why: one.why as TeamCannot["why"] }
					: undefined;
			});
			return changes.length || cannot.length ? { state: "sign", changes, cannot } : undefined;
		}
		case "notAnOwner": {
			const back = record(doc.back);
			const owner = back?.by === "owner" ? readNamed(back.owner) : undefined;
			return {
				state: "notAnOwner",
				...(owner ? { back: { by: "owner" as const, owner } } : back?.by === "newInvite" ? { back: { by: "newInvite" as const } } : {}),
			};
		}
		case "unread":
			return { state: "unread" };
		default:
			return undefined;
	}
}

/** One of the person's own changes. `anyRole`: an admission to a role this
 * build has no word for is kept, without its role, as one that can't be
 * signed is shown (the lead's review of #1904). */
function readOwnChange(value: unknown, anyRole = false): TeamOwnChange | undefined {
	const doc = record(value);
	const person = readNamed(doc?.person);
	if (!doc || !person || (doc.kind !== "removal" && doc.kind !== "admission")) return undefined;
	const role = text(doc.role) ? ROLES.get(doc.role) : undefined;
	// An admission to sign says what it admits as.
	if (doc.kind === "admission" && !role && !anyRole) return undefined;
	return { kind: doc.kind, person, ...(role ? { role } : {}) };
}

/** What signing again came to: how many went, and whether the host's log
 * moved meanwhile. */
export function readSignedAgain(value: unknown): TeamSignedAgain {
	const doc = record(value);
	return {
		signed: count(doc?.signed) ? doc.signed : 0,
		...(doc?.moved === true ? { moved: true as const } : {}),
		...(text(doc?.unsigned) && UNSIGNED.has(doc.unsigned)
			? { unsigned: doc.unsigned as NonNullable<TeamSignedAgain["unsigned"]> }
			: {}),
		...(record(doc?.stopped) ? { stopped: readTeamError(doc?.stopped).refused } : {}),
	};
}

function readNamed(value: unknown): TeamNamed | undefined {
	const doc = record(value);
	if (!doc || !filled(doc.principal) || !filled(doc.handle)) return undefined;
	return { principal: doc.principal, handle: doc.handle, ...(filled(doc.name) ? { name: doc.name } : {}) };
}

function readPerson(item: unknown): TeamPrincipal | undefined {
	const doc = record(item);
	if (!doc || !text(doc.principal) || !text(doc.handle)) return undefined;
	return {
		kind: "person" as const,
		id: doc.principal,
		name: text(doc.name) ? doc.name : doc.handle,
		handle: doc.handle,
		role: (text(doc.role) && ROLES.get(doc.role)) || "member",
		...(doc.gone === true ? { gone: true as const } : {}),
	};
}

/** A device client's error, as the view's notice: the host's refusal by
 * its own reason, a refusal at the system's prompt by why, what this app's
 * own record or rules do not allow by why (`link.spent`, `display_name.digits`,
 * `another_join`, ...), and anything else by its code. */
export function readTeamError(value: unknown): TeamRefused {
	const doc = record(value);
	if (!doc || !text(doc.code)) return UNREADABLE;
	if (doc.code === "team_refused") return readRefusal(doc.refusal) ?? { refused: { reason: "refused" } };
	if (doc.code === "team_unreachable") return { refused: { reason: "unavailable" } };
	if (doc.code === "team_not_confirmed" && text(doc.because))
		return { refused: { reason: `presence.${doc.because}` } };
	if (doc.code === "team_too_many_unsent" && count(doc.unsent))
		return { refused: { reason: "too_many_unsent", count: doc.unsent } };
	if (doc.code === "team_not_allowed" && text(doc.because)) return { refused: { reason: doc.because } };
	if (doc.code === "team_hosting_failed" && text(doc.because))
		return { refused: { reason: `hosting.${doc.because}` } };
	return { refused: { reason: doc.code.replace(/^team_/, "") } };
}

/** What a device client's watch tells: a checked batch, that the watch
 * ended (by its code), or nothing the view acts on. */
export type TeamNews =
	| { news: "watched"; watched: TeamWatched; more: boolean }
	| { news: "ended"; code: string }
	| { news: "other" };

export function readNews(value: unknown): TeamNews {
	const doc = record(value);
	switch (doc?.news) {
		case "watched": {
			if (!Array.isArray(doc.events)) return { news: "other" };
			const checked = readChecked(doc, each(doc.conflicting, readConflicting));
			const missing = each(doc.missing, readMissing);
			return {
				news: "watched",
				watched: {
					gap: doc.gap === true,
					// A message event's message came checked, or not at all.
					events: readEvents(doc.events, readShownMessage),
					...(missing.length ? { missing } : {}),
					...(checked ? { checked } : {}),
				},
				more: doc.more === true,
			};
		}
		case "ended":
			return { news: "ended", code: text(doc.code) ? doc.code : "team_stopped" };
		default:
			return { news: "other" };
	}
}

function readEvents(
	events: readonly unknown[],
	readOne: (item: unknown) => TeamMessage | undefined,
): TeamEvent[] {
	return events.map((item) => {
		const event = readEvent(item);
		if ("message" in event) {
			const message = readOne(item);
			return message ? { ...event, message } : { event: "unknown" as const };
		}
		return event;
	});
}

/** A host's own watch page (`{ answer: "watched", with }`), where nobody
 * signs: what it tells, with each message shown as `mark` says, and where
 * to go on from. */
export function readHostWatched(
	value: unknown,
	mark: TeamMark,
): { watched: TeamWatched; cursor: string; more: boolean } | TeamRefused {
	const doc = record(value);
	const body = record(doc?.with);
	if (doc?.answer !== "watched" || !body || !Array.isArray(body.events) || !text(body.cursor))
		return UNREADABLE;
	return {
		watched: {
			gap: body.gap === true,
			events: readEvents(body.events, (item) => readMarked(item, mark)),
		},
		cursor: body.cursor,
		more: body.more === true,
	};
}

/** A change the person made that the host has not answered yet: the device
 * client keeps it and sends it again exactly as it went. */
export interface TeamUnsentChange {
	conversation: ConversationId;
	change: "post" | "edit" | "delete";
	/** The client id of the message it is a change to (a post's own). */
	message: string;
	/** An edit's or deletion's message. */
	seq?: number;
	/** A post's thread. */
	thread?: number;
	/** A post's or edit's body. */
	body?: string;
	/** Whom a post mentions. */
	mentions?: readonly PrincipalId[];
	/** The host was asked since and does not have it: only the person's word
	 * sends it now. */
	notSent?: true;
}

/** What the device keeps of a change until the host answers it: nothing of
 * one that is no message's. */
export function keptChange(command: TeamCommand): TeamUnsentChange | undefined {
	if (command.do === "post") {
		const { conversation, clientId: message, thread, body, mentions } = command;
		return {
			conversation,
			change: "post",
			message,
			...(thread === undefined ? {} : { thread }),
			body,
			...(mentions.length ? { mentions } : {}),
		};
	}
	if (command.do !== "edit" && command.do !== "delete") return undefined;
	const { conversation, seq, target } = command;
	const kept = { conversation, change: command.do, message: target.clientId, seq };
	return command.do === "edit" ? { ...kept, body: command.body } : kept;
}

export function readUnsent(value: unknown): readonly TeamUnsentChange[] {
	return each(value, (item) => {
		const doc = record(item);
		if (!doc || !text(doc.conversation) || !text(doc.message)) return undefined;
		if (doc.change !== "post" && doc.change !== "edit" && doc.change !== "delete") return undefined;
		const mentions = each(doc.mentions, (id) => (text(id) ? id : undefined));
		return {
			conversation: doc.conversation,
			change: doc.change,
			message: doc.message,
			...(count(doc.seq) ? { seq: doc.seq } : {}),
			...(count(doc.thread) ? { thread: doc.thread } : {}),
			...(text(doc.body) ? { body: doc.body } : {}),
			...(mentions.length ? { mentions } : {}),
		};
	});
}

/** What trying every kept change again came to. */
export interface TeamAgain {
	answered: number;
	/** The messages whose change the host refused, kept no longer, and why. */
	refused: readonly { message: string; notice: TeamNotice }[];
	/** Those still not sent: the first got no answer, and the rest wait. */
	unsent: number;
}

export function readAgain(value: unknown): TeamAgain | TeamRefused {
	const doc = record(value);
	if (!doc || !count(doc.answered) || !Array.isArray(doc.refused) || !count(doc.unsent)) return UNREADABLE;
	const refused = each(doc.refused, (item) => {
		const message = record(item)?.message;
		return text(message) ? { message, notice: readTeamError(item).refused } : undefined;
	});
	return { answered: doc.answered, refused, unsent: doc.unsent };
}

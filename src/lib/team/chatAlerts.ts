// Which team messages alert this person while Dure runs (#1631): a direct
// message or a mention that is new to this app, that a person signed, and
// that what the person chose for the conversation lets through. The reasons
// and that choice are the core's (`crates/dure-app/team/src/notify.rs`).
// The host does not serve its own queue of alerts to devices, so the app
// decides from what its watch brings.
import type { TeamWatched } from "@/lib/team/client/contract";
import { placeNotice } from "@/lib/team/client/placeConflicts";
import type { WorkspaceState } from "@/lib/team/client/workspaceState";
import { agentChannel } from "@/lib/team/agentChannels";
import { t } from "@/lib/i18n";
import { messagePreview } from "@/lib/team/messageContent";
import type {
	ChatMessagePlace,
	ConversationId,
	OrganizationId,
	PrincipalId,
	TeamMessage,
	TeamNotificationPref,
} from "@/lib/team/teamModel";

/** Why a message alerts: the core's `AlertReason`, strongest first. */
export type ChatAlertReason = "mention" | "direct";

export type { ChatMessagePlace } from "@/lib/team/teamModel";

/** A message that alerts this person once its author is named. */
export interface ChatAlertCandidate extends ChatMessagePlace {
	seq: number;
	reason: ChatAlertReason;
	author: PrincipalId;
	/** The channel's name, as the host gave it, for a message in a channel. */
	channel?: string;
	/** Its first line, as the view reads it. */
	preview: string;
}

/** A message that alerts, with its author's name from the membership log
 * this app followed. */
export interface ChatAlert extends ChatAlertCandidate {
	sender: string;
}

/** What each choice of level lets through (`notify::alerts`). A level this
 * build has no word for was chosen by someone, so it is not read as all:
 * being named is the least any level but none alerts by. */
const LEVEL_ALERTS: Readonly<
	Record<TeamNotificationPref["level"], readonly ChatAlertReason[]>
> = {
	all: ["mention", "direct"],
	mentions: ["mention"],
	unknown: ["mention"],
	none: [],
};

/** Whether what the person chose for a conversation lets `reason` alert
 * them at `nowMs`. Nothing chosen lets everything through. */
export function alertsByChoice(
	reason: ChatAlertReason,
	choice: TeamNotificationPref | undefined,
	nowMs: number,
): boolean {
	if (!choice) return true;
	if (choice.mutedUntilMs !== undefined && nowMs < choice.mutedUntilMs)
		return false;
	return LEVEL_ALERTS[choice.level].includes(reason);
}

/** In a private channel the owner made for an agent, the teammate's
 * messages are addressed to the owner even without an explicit mention.
 * A renamed or repurposed channel goes back to ordinary channel alerts.
 * The workspace log is always read. The channel roster and grants are
 * read on demand, so also check those when the window has them. */
export function linkedQuestionChannel(state: WorkspaceState) {
	const { workspace, listed, people } = state;
	if (workspace.personal || !workspace.founded || !workspace.manages ||
		state.memoryBroken || state.membershipConflict || state.peopleOutOfDate || state.restored) return;
	const link = agentChannel(workspace.id);
	if (!link) return;
	const conversation = listed.get(link.conversation)?.conversation;
	if (conversation?.kind !== "channel" || conversation.visibility !== "private" ||
		conversation.name !== link.agentName || placeNotice(conversation, state.placeConflicts.get(link.conversation))) return;
	const owner = people.get(workspace.principal);
	if (owner?.kind !== "person" || owner.role !== "owner" || owner.gone) return;
	const guests = [...people.values()].filter((person) => person.kind === "person" && !person.gone && person.id !== owner.id);
	const guest = guests[0];
	if (guests.length !== 1 || guest.kind !== "person" || (guest.role ?? "member") !== "member") return;
	const members = state.members.get(link.conversation);
	const grants = state.conversationGrants.get(link.conversation);
	if (state.moreMembers.has(link.conversation) || (grants && !grants.includes("thread.reply")) ||
		(members && (members.length !== 2 || !members.includes(owner.id) || !members.includes(guest.id)))) return;
	return link;
}

const messageKey = (message: Pick<TeamMessage, "conversation" | "seq">) =>
	`${message.conversation}\u0000${message.seq}`;

/** Each message a batch posted, as the batch leaves it: an edit or a
 * deletion later in the same batch is what it says now. */
function postedIn(watched: TeamWatched): TeamMessage[] {
	const posted = new Map<string, TeamMessage>();
	for (const event of watched.events) {
		if (event.event === "posted") {
			if (!posted.has(messageKey(event.message)))
				posted.set(messageKey(event.message), event.message);
		} else if (event.event === "edited" || event.event === "deleted") {
			if (posted.has(messageKey(event.message)))
				posted.set(messageKey(event.message), event.message);
		}
	}
	return [...posted.values()];
}

/** The messages one applied watch batch brings that alert this person,
 * in the order they came. `before` and `after` are the workspace as held
 * before and after the batch.
 *
 * A message alerts only when it is newer than the newest one this app knew
 * of in its conversation, the same test that counts it unread, so a watch
 * that comes back and tells again what it told never alerts twice. A gap
 * passed something over and is read again, not alerted. */
export function chatAlertCandidates(
	before: WorkspaceState,
	watched: TeamWatched,
	after: WorkspaceState,
	nowMs: number,
): ChatAlertCandidate[] {
	if (watched.gap) return [];
	return postedIn(watched).flatMap((message): ChatAlertCandidate[] => {
		// One in a conversation not listed yet waits for it
		// (`unlistedMessages`).
		if (!after.listed.has(message.conversation)) return [];
		const knew =
			before.listed.get(message.conversation)?.conversation.lastSeq ?? 0;
		if (message.seq <= knew) return [];
		const alert = alertOf(message, after, nowMs);
		return alert ? [alert] : [];
	});
}

/** The messages one applied batch brings in conversations the workspace
 * does not list yet, as when the app starts: whether one alerts depends on
 * its conversation and what the person chose there, so it is judged once
 * the conversation is listed (`listedAlert`). Only what a person other than
 * this one signed, and nothing deleted. */
export function unlistedMessages(
	watched: TeamWatched,
	after: WorkspaceState,
): TeamMessage[] {
	if (watched.gap) return [];
	const viewer = after.workspace.principal;
	return postedIn(watched).filter(
		(message) =>
			!after.listed.has(message.conversation) &&
			message.author !== viewer &&
			message.shownAs === "signed" &&
			message.deletedAtMs === undefined,
	);
}

/** What a message that came before its conversation was listed alerts for
 * once `state` lists that: as any other message, while the person has not
 * read it. */
export function listedAlert(
	message: TeamMessage,
	state: WorkspaceState,
	nowMs: number,
): ChatAlertCandidate | undefined {
	const listed = state.listed.get(message.conversation);
	if (!listed || message.seq <= listed.lastReadSeq) return undefined;
	return alertOf(message, state, nowMs);
}

/** What `message` alerts this person for, as it reads in `after`: nothing
 * when it is theirs, deleted or not signed by a person, or when it neither
 * names them nor is in their direct conversation, or what they chose for
 * the conversation does not let its reason through. */
function alertOf(
	message: TeamMessage,
	after: WorkspaceState,
	nowMs: number,
): ChatAlertCandidate | undefined {
	const viewer = after.workspace.principal;
	// Only what a person signed: whom it is from is checked, and their
	// name is the membership log's. Nothing taken down or deleted.
	if (
		message.author === viewer ||
		message.shownAs !== "signed" ||
		message.deletedAtMs !== undefined
	)
		return undefined;
	const listed = after.listed.get(message.conversation);
	const conversation = listed?.conversation;
	const direct = conversation?.kind === "dm"
		? conversation.parties?.includes(viewer)
		: linkedQuestionChannel(after)?.conversation === message.conversation;
	const reason: ChatAlertReason | undefined = message.mentions.includes(viewer)
		? "mention"
		: direct
			? "direct"
			: undefined;
	if (!reason || !alertsByChoice(reason, listed?.notifications, nowMs))
		return undefined;
	return {
		organization: after.workspace.id,
		conversation: message.conversation,
		seq: message.seq,
		...(message.threadRoot === undefined ? {} : { thread: message.threadRoot }),
		reason,
		author: message.author,
		...(conversation?.kind === "channel" && conversation.name
			? { channel: conversation.name }
			: {}),
		preview: messagePreview(message.body),
	};
}

/** What a later batch did to the message at `conversation` and `seq`: the
 * message as its last edit or deletion leaves it, `purged`, or nothing when
 * the batch does not touch it. */
function laterOf(
	place: { conversation: ConversationId; seq: number },
	watched: TeamWatched,
): TeamMessage | "purged" | undefined {
	let later: TeamMessage | undefined;
	for (const event of watched.events) {
		if (event.event === "purged") {
			if (
				event.conversation === place.conversation &&
				place.seq <= event.through
			)
				return "purged";
		} else if (
			(event.event === "edited" || event.event === "deleted") &&
			event.message.conversation === place.conversation &&
			event.message.seq === place.seq
		)
			later = event.message;
	}
	return later;
}

/** Whether a later batch deleted, took down, purged or edited the message
 * at `conversation` and `seq`. */
export function messageChangedIn(
	place: { conversation: ConversationId; seq: number },
	watched: TeamWatched,
): boolean {
	return laterOf(place, watched) !== undefined;
}

/** An alert still waiting to go out, as a later applied batch leaves it:
 * as it was when the batch does not touch its message, as the message
 * reads now after an edit that still alerts, and nothing once the message
 * is deleted, taken down, purged, or edited so that it no longer alerts. */
export function waitingAlertAfter<Alert extends ChatAlertCandidate>(
	waiting: Alert,
	watched: TeamWatched,
	after: WorkspaceState,
	nowMs: number,
): Alert | undefined {
	if (waiting.organization !== after.workspace.id) return waiting;
	const later = laterOf(waiting, watched);
	if (later === undefined) return waiting;
	const now = later === "purged" ? undefined : alertOf(later, after, nowMs);
	return now ? { ...waiting, ...now } : undefined;
}

/** A message of `organization` waiting for its conversation to be listed,
 * as a later applied batch leaves it: purged ones go. */
export function waitingMessageAfter(
	waiting: TeamMessage,
	organization: OrganizationId,
	watched: TeamWatched,
	after: WorkspaceState,
): TeamMessage | undefined {
	if (organization !== after.workspace.id) return waiting;
	const later = laterOf(waiting, watched);
	return later === "purged" ? undefined : (later ?? waiting);
}

/** The name an alert's author is shown by: a person's, from the membership
 * log this app followed, or nothing while it does not name them. */
export function senderName(
	state: WorkspaceState | undefined,
	author: PrincipalId,
): string | undefined {
	const principal = state?.people.get(author);
	return principal?.kind === "person" ? principal.name : undefined;
}

/** More alerts than this at once go out as one summary. */
const MAX_SEPARATE_ALERTS = 3;

/** One system notification. */
export interface ChatAlertNotice {
	title: string;
	body: string;
	/** Its exact id: the one notification adapter shows each once. */
	eventId: string;
	/** What a click on it opens. */
	opens: ChatMessagePlace & { seq: number };
}

/** What a message says when its first line has no words. */
const WORDLESS: Readonly<Record<ChatAlertReason, string>> = {
	mention: "team.alert.mentioned",
	direct: "team.alert.messaged",
};

/** The id of the notification for one message. */
export function chatAlertEventId(
	alert: Pick<ChatAlertCandidate, "organization" | "conversation" | "seq">,
): string {
	return `team:${JSON.stringify([alert.organization, alert.conversation, alert.seq])}`;
}

/** The message an alert is about, where a click on it opens. */
function placeOf({
	organization,
	conversation,
	seq,
	thread,
}: ChatAlert): ChatAlertNotice["opens"] {
	return {
		organization,
		conversation,
		seq,
		...(thread === undefined ? {} : { thread }),
	};
}

function topLevel({
	thread: _thread,
	...place
}: ChatAlertNotice["opens"]): ChatAlertNotice["opens"] {
	return place;
}

function noticeOf(alert: ChatAlert): ChatAlertNotice {
	return {
		title:
			alert.reason === "mention" && alert.channel
				? t("team.alert.inChannel", {
						name: alert.sender,
						channel: alert.channel,
					})
				: alert.sender,
		body: alert.preview || t(WORDLESS[alert.reason]),
		eventId: chatAlertEventId(alert),
		opens: placeOf(alert),
	};
}

/** A notification, and the message whose text it shows when it shows one:
 * an alert's own, or a summary of one conversation's newest. A summary of
 * several conversations shows only how many. */
export interface ShownNotice {
	notice: ChatAlertNotice;
	shows?: Pick<ChatAlert, "organization" | "conversation" | "seq">;
}

/** What a catch-up counts from the list, where it did not read. */
export interface UncountedAlerts {
	messages: number;
	conversations: number;
}

const NONE_UNCOUNTED: UncountedAlerts = { messages: 0, conversations: 0 };

/** The notifications for alerts that came together: one each, or one
 * summary when there are more than a few. A catch-up's go `together`: one
 * notification at most, which also counts `rest`. */
export function chatAlertNotices(
	alerts: readonly ChatAlert[],
	options: { together?: boolean; rest?: UncountedAlerts } = {},
): ChatAlertNotice[] {
	return shownNotices(alerts, options).map(({ notice }) => notice);
}

/** `chatAlertNotices`, each with the message whose text it shows. */
export function shownNotices(
	alerts: readonly ChatAlert[],
	{
		together = false,
		rest = NONE_UNCOUNTED,
	}: { together?: boolean; rest?: UncountedAlerts } = {},
): ShownNotice[] {
	// A summary is named and opened by a message it tells of.
	if (alerts.length === 0) return [];
	const separate = together
		? alerts.length <= 1 && rest.messages === 0
		: alerts.length <= MAX_SEPARATE_ALERTS;
	if (separate)
		return alerts.map((alert) => ({ notice: noticeOf(alert), shows: alert }));
	const count = alerts.length + rest.messages;
	const conversations =
		new Set(
			alerts.map((alert) => `${alert.organization}\u0000${alert.conversation}`),
		).size + rest.conversations;
	// Named by its newest message: the same burst told again is the same
	// summary. A click opens the newest message's conversation, at its top
	// level.
	const summaryId = (newest: ChatAlert) =>
		`team-summary:${chatAlertEventId(newest).slice("team:".length)}`;
	if (conversations > 1) {
		const last = alerts[alerts.length - 1];
		return [
			{
				notice: {
					title: t("team.alert.summaryTitle"),
					body: t("team.alert.summary", { count, conversations }),
					eventId: summaryId(last),
					opens: topLevel(placeOf(last)),
				},
			},
		];
	}
	// One conversation reads as its newest message, and how many more came
	// before it. Alerts come in the order their authors were named, so the
	// newest is the one its conversation numbered last.
	const newest = alerts.reduce((last, alert) =>
		alert.seq > last.seq ? alert : last,
	);
	const { title, body } = noticeOf(newest);
	const more = t("team.alert.summaryMore", { count: count - 1 });
	return [
		{
			notice: {
				title,
				body: `${body}\n${more}`,
				eventId: summaryId(newest),
				opens: topLevel(placeOf(newest)),
			},
			shows: newest,
		},
	];
}

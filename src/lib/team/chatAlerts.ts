// Which team messages alert this person while Dure runs (#1631): a direct
// message or a mention that is new to this app, that a person signed, and
// that what the person chose for the conversation lets through. The reasons
// and that choice are the core's (`crates/dure-app/team/src/notify.rs`).
// The host does not serve its own queue of alerts to devices, so the app
// decides from what its watch brings.
import type { TeamWatched } from "@/lib/team/client/contract";
import type { WorkspaceState } from "@/lib/team/client/workspaceState";
import { t } from "@/lib/i18n";
import { messagePreview } from "@/lib/team/messageContent";
import type {
	ConversationId,
	OrganizationId,
	PrincipalId,
	TeamConversation,
	TeamMessage,
	TeamNotificationPref,
} from "@/lib/team/teamModel";

/** Why a message alerts: the core's `AlertReason`, strongest first. */
export type ChatAlertReason = "mention" | "direct";

/** Where a message is: what a window that shows it shows. */
export interface ChatMessagePlace {
	organization: OrganizationId;
	conversation: ConversationId;
	/** The root of the thread it is a reply in. */
	thread?: number;
}

/** A message that alerts this person once its author is named. */
export interface ChatAlertCandidate extends ChatMessagePlace {
	seq: number;
	reason: ChatAlertReason;
	author: PrincipalId;
	/** What the conversation is, when this app lists it. */
	kind?: TeamConversation["kind"];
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
	const viewer = after.workspace.principal;
	return postedIn(watched).flatMap((message): ChatAlertCandidate[] => {
		const knew =
			before.listed.get(message.conversation)?.conversation.lastSeq ?? 0;
		if (message.seq <= knew) return [];
		// Only what a person signed: whom it is from is checked, and their
		// name is the membership log's. Nothing taken down or deleted.
		if (
			message.author === viewer ||
			message.shownAs !== "signed" ||
			message.deletedAtMs !== undefined
		)
			return [];
		const listed = after.listed.get(message.conversation);
		const conversation = listed?.conversation;
		const reason: ChatAlertReason | undefined = message.mentions.includes(
			viewer,
		)
			? "mention"
			: conversation?.kind === "dm" && conversation.parties?.includes(viewer)
				? "direct"
				: undefined;
		if (!reason || !alertsByChoice(reason, listed?.notifications, nowMs))
			return [];
		return [
			{
				organization: after.workspace.id,
				conversation: message.conversation,
				seq: message.seq,
				...(message.threadRoot === undefined
					? {}
					: { thread: message.threadRoot }),
				reason,
				author: message.author,
				...(conversation ? { kind: conversation.kind } : {}),
				...(conversation?.kind === "channel" && conversation.name
					? { channel: conversation.name }
					: {}),
				preview: messagePreview(message.body),
			},
		];
	});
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

/** The conversation an alert is in, as the Channels list names it: the
 * other person of a direct conversation, or a channel's name. Nothing for a
 * channel whose name the host did not give. */
function conversationName(alert: ChatAlert): string | undefined {
	if (alert.kind === "dm") return alert.sender;
	return alert.channel === undefined ? undefined : `#${alert.channel}`;
}

/** The notifications for alerts that came together: one each, or one
 * summary when there are more than a few. */
export function chatAlertNotices(
	alerts: readonly ChatAlert[],
): ChatAlertNotice[] {
	if (alerts.length <= MAX_SEPARATE_ALERTS) return alerts.map(noticeOf);
	const conversations = new Set(
		alerts.map((alert) => `${alert.organization}\u0000${alert.conversation}`),
	).size;
	const newest = alerts[alerts.length - 1];
	// One conversation is named, as its row in Channels names it.
	const named = conversations === 1 ? conversationName(newest) : undefined;
	return [
		{
			title: named ?? t("team.alert.summaryTitle"),
			body:
				conversations === 1
					? t("team.alert.summaryCount", { count: alerts.length })
					: t("team.alert.summary", { count: alerts.length, conversations }),
			// Named by its newest message: the same burst told again is the
			// same summary.
			eventId: `team-summary:${chatAlertEventId(newest).slice("team:".length)}`,
			// The conversation of the newest message, at its top level.
			opens: topLevel(placeOf(newest)),
		},
	];
}

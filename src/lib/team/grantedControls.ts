// Which controls the Channels view shows: only those for actions the host
// grants the reader in the conversation (`Query::Granted`), and among them
// only those that fit the message. Action names are the core's
// (`crates/dure-app/team/src/names.rs`).
import { isSecretAsk, isSentSecret, type PrincipalId, type TeamMessage } from "@/lib/team/teamModel";

const ACTION = {
	post: "message.post",
	reply: "thread.reply",
	react: "reaction.add",
	mentionPerson: "mention.person",
	mentionAgent: "mention.agent",
	upload: "file.upload",
	createChannel: "conversation.create",
	openDirectMessage: "dm.open",
	invite: "member.invite",
	moderates: "conversation.moderate",
	manage: "organization.manage",
} as const;

export interface MessageControls {
	react: boolean;
	/** Reply to this one message, in the conversation's box. */
	answer: boolean;
	reply: boolean;
	/** Copy its words: whoever reads a message may, whatever the host grants. */
	copy: boolean;
	edit: boolean;
	remove: boolean;
	/** Take someone else's message down: an owner's, in a channel. */
	takeDown: boolean;
}

/** For a message nothing is done to, such as one that was removed. */
export const NO_MESSAGE_CONTROLS: MessageControls = {
	react: false,
	answer: false,
	reply: false,
	copy: false,
	edit: false,
	remove: false,
	takeDown: false,
};

/** Where a message is, for what an owner may do there. */
export interface MessagePlace {
	/** Whether the conversation is a channel: a direct one has no owner's say. */
	channel: boolean;
	/** What the host grants the reader on the organization itself. */
	organizationGranted: readonly string[];
	/** Nothing is written there until the person says so (`placeNotice`). */
	closed?: boolean;
	/** The reader's edit of the message is kept, not sent yet: it goes before
	 * any other change to the message. */
	keptEdit?: boolean;
	/** A direct conversation whose host keeps which message a message
	 * answers. */
	answers?: boolean;
}

/** Whether a message offers whole-message Copy on desktop and phone (#4837). */
export function canCopyMessage(message: TeamMessage): boolean {
	return (
		message.deletedAtMs === undefined &&
		message.shownAs !== "removed" &&
		!isSecretAsk(message) &&
		!(isSentSecret(message) && message.editedAtMs === undefined) &&
		message.body.trim() !== ""
	);
}

export function messageControls(
	granted: readonly string[],
	message: TeamMessage,
	viewer: PrincipalId,
	/** Shown in a thread panel, where every message is already in the thread. */
	inThread: boolean,
	place: MessagePlace,
): MessageControls {
	const live = message.deletedAtMs === undefined;
	// The core grants `message.edit_own` and `message.delete_own` on the
	// message itself, to its author only, through the same conversation
	// roles that carry `message.post`; a conversation's own grants never
	// list them. So: one's own live message where one may post.
	const own = live && message.author === viewer && granted.includes(ACTION.post);
	return {
		react: live && granted.includes(ACTION.react),
		answer:
			live &&
			!inThread &&
			message.threadRoot === undefined &&
			!isSecretAsk(message) &&
			place.answers === true &&
			!place.closed &&
			granted.includes(ACTION.post),
		reply:
			live &&
			!inThread &&
			message.threadRoot === undefined &&
			granted.includes(ACTION.reply),
		// A message of files alone, a secret card, or an unedited sent secret has no words to copy.
		copy: canCopyMessage(message),
		// The host keeps a question and a chosen answer as they were sent.
		edit: own && !message.ask && message.answers?.value === undefined && !place.closed,
		remove: own && !(place.closed && place.keptEdit),
		// As the host decides it (policy v1): an owner moderates through the
		// organization's role (conversation.moderate) in a channel they are a
		// member of (conversation.moderator requires conversation.member,
		// the one person role that posts). The message's moderation itself is
		// granted on the message, which a channel's grants never list. One's
		// own goes by delete. The host judges the take-down again.
		takeDown:
			live &&
			message.author !== viewer &&
			place.channel &&
			granted.includes(ACTION.post) &&
			place.organizationGranted.includes(ACTION.moderates) &&
			place.organizationGranted.includes(ACTION.manage),
	};
}

export interface ComposerControls {
	/** Whether the reader may write here at all, top level or in a thread. */
	write: boolean;
	mentionPeople: boolean;
	mentionAgents: boolean;
	upload: boolean;
}

export function composerControls(
	granted: readonly string[],
	inThread: boolean,
): ComposerControls {
	return {
		write: granted.includes(inThread ? ACTION.reply : ACTION.post),
		mentionPeople: granted.includes(ACTION.mentionPerson),
		mentionAgents: granted.includes(ACTION.mentionAgent),
		upload: granted.includes(ACTION.upload),
	};
}

export interface OrganizationControls {
	createChannel: boolean;
	openDirectMessage: boolean;
	/** Make an invite: an owner's, on a device the host lets manage. */
	invite: boolean;
}

/** What may be started in an organization: each needs an action the host
 * grants on the organization (a viewer is granted none of them). */
export function organizationControls(granted: readonly string[]): OrganizationControls {
	return {
		createChannel: granted.includes(ACTION.createChannel),
		openDirectMessage: granted.includes(ACTION.openDirectMessage),
		invite: granted.includes(ACTION.invite),
	};
}

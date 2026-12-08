// Which controls the Channels view shows: only those for actions the host
// grants the reader in the conversation (`Query::Granted`), and among them
// only those that fit the message. Action names are the core's
// (`crates/dure-app/team/src/names.rs`).
import type { PrincipalId, TeamMessage } from "@/lib/team/teamModel";

const ACTION = {
	post: "message.post",
	reply: "thread.reply",
	editOwn: "message.edit_own",
	deleteOwn: "message.delete_own",
	react: "reaction.add",
	mentionPerson: "mention.person",
	mentionAgent: "mention.agent",
	upload: "file.upload",
} as const;

export interface MessageControls {
	react: boolean;
	reply: boolean;
	edit: boolean;
	remove: boolean;
}

export function messageControls(
	granted: readonly string[],
	message: TeamMessage,
	viewer: PrincipalId,
	/** Shown in a thread panel, where every message is already in the thread. */
	inThread: boolean,
): MessageControls {
	const live = message.deletedAtMs === undefined;
	const own = live && message.author === viewer;
	return {
		react: live && granted.includes(ACTION.react),
		reply:
			live &&
			!inThread &&
			message.threadRoot === undefined &&
			granted.includes(ACTION.reply),
		edit: own && !message.question && granted.includes(ACTION.editOwn),
		remove: own && granted.includes(ACTION.deleteOwn),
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

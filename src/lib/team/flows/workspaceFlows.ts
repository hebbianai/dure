// The workspace flows' decisions that need no screen: how a code is
// written, which channels an invite can bring someone into, and the order
// and words of the lists the flows show.
import type {
	TeamCreateDraft,
	TeamJoinProgress,
	TeamOpenInvite,
	TeamWaitingJoin,
} from "@/lib/team/flows/flowsModel";
import type { TeamListedConversation } from "@/lib/team/teamModel";

/** The most conversations one invite brings someone into
 * (`MAX_INVITE_CONVERSATIONS` in the core's join). */
export const MAX_INVITE_CONVERSATIONS = 20;

/** The longest a dialog stays undismissable for a request whose answer
 * lives only there, from when the request starts: time for the person to
 * answer the OS prompt, then the host's 60-second call deadline (9.4) and
 * dialing. A request still running past it is overdue, and the person may
 * close the dialog rather than wait on it. */
export const HOLD_LIMIT_MS = 180_000;

/** A 6-digit code as people read it out: two groups of three (5.4). */
export function formatJoinCode(code: string): string {
	return /^\d{6}$/.test(code) ? `${code.slice(0, 3)} ${code.slice(3)}` : code;
}

/** The client id a create sends. Sending the same draft again is a retry
 * and keeps the last id, so it names the same workspace (section 6); any
 * change makes it another request, under a new id. */
export function createClientId(
	last: TeamCreateDraft | undefined,
	draft: Omit<TeamCreateDraft, "clientId">,
	mint: () => string,
): string {
	return last &&
		last.name === draft.name &&
		last.displayName === draft.displayName
		? last.clientId
		: mint();
}

/** What lets the inviter bring someone into a channel: adding a person to
 * it (the core grants `conversation.member.add` to a channel's members,
 * from slice 2a-3c of the core train), or joining it (an open channel). The
 * host checks again when the invite is made and when the join is admitted
 * (4.5, the join's `may_bring`). */
const BRINGS = ["conversation.member.add", "conversation.join"];

/** The channels an invite can name, by name. Never a direct conversation. */
export function inviteChannels(
	listed: readonly TeamListedConversation[],
): TeamListedConversation[] {
	return listed
		.filter(
			(each) =>
				each.conversation.kind === "channel" &&
				BRINGS.some((action) => each.granted.includes(action)),
		)
		.sort((a, b) =>
			(a.conversation.name ?? "").localeCompare(b.conversation.name ?? ""),
		);
}

/** Joins ready to admit first, then the ones still answering, each by the
 * invite that ends soonest. */
export function waitingInOrder(
	waiting: readonly TeamWaitingJoin[],
): TeamWaitingJoin[] {
	const rank = (join: TeamWaitingJoin) => (join.stage === "ready" ? 0 : 1);
	return [...waiting].sort(
		(a, b) => rank(a) - rank(b) || a.expiresAtMs - b.expiresAtMs,
	);
}

export function invitesInOrder(
	invites: readonly TeamOpenInvite[],
): TeamOpenInvite[] {
	return [...invites].sort((a, b) => a.expiresAtMs - b.expiresAtMs);
}

/** One line for a join this app runs, where it is listed beside the
 * workspaces: what it waits for, or how it ended. */
export function joinStatusKey(progress: TeamJoinProgress): string {
	switch (progress.stage) {
		case "joining":
			return "team.flows.join.status.joining";
		case "waiting":
			return "team.flows.join.status.waiting";
		case "code":
			return progress.matched
				? "team.flows.join.status.admitting"
				: "team.flows.join.status.code";
		case "joined":
			return "team.flows.join.status.joined";
		case "ended":
			return "team.flows.join.status.ended";
	}
}

/** Whether a join needs the person: a code to read out and confirm. */
export function joinNeedsPerson(progress: TeamJoinProgress): boolean {
	return progress.stage === "code" && !progress.matched;
}

/** Words for each invite role: its name and what it lets someone do. */
export const INVITE_ROLES = [
	{
		role: "member",
		label: "team.flows.role.member",
		description: "team.flows.role.memberDescription",
	},
	{
		role: "owner",
		label: "team.flows.role.owner",
		description: "team.flows.role.ownerDescription",
	},
	{
		role: "viewer",
		label: "team.flows.role.viewer",
		description: "team.flows.role.viewerDescription",
	},
] as const;

export function inviteRoleLabel(role: TeamOpenInvite["role"]): string {
	return (
		INVITE_ROLES.find((each) => each.role === role)?.label ??
		"team.flows.role.member"
	);
}

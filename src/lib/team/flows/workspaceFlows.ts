// The workspace flows' decisions that need no screen: how a code is
// written, which channels an invite can bring someone into, and the order
// and words of the lists the flows show.
import type {
	TeamCreateDraft,
	TeamFlowsSnapshot,
	TeamHostedWorkspace,
	TeamJoinProgress,
	TeamMember,
	TeamOpenInvite,
	TeamWaitingJoin,
	TeamWorkspace,
} from "@/lib/team/flows/flowsModel";
import { organizationControls } from "@/lib/team/grantedControls";
import type { ConversationKey, TeamChannelsSnapshot, TeamListedConversation } from "@/lib/team/teamModel";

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
		last.agentQuestions === draft.agentQuestions &&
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

/** Agent questions are for workspaces this app founded and still hosts,
 * with a current membership log that agrees with the host. */
export function ownedAgentWorkspace(
	flows: TeamFlowsSnapshot,
	channels: TeamChannelsSnapshot,
	organization: string,
) {
	const workspace = flows.workspaces.find((each) => each.id === organization);
	const here = flows.hosted.find((each) => each.id === organization);
	const team = channels.organizations.find((each) => each.id === organization);
	if (!here?.created || here.state !== "active" || !workspace?.manages || workspace.role !== "owner" ||
		!team?.owner || team.personal || team.memoryBroken || team.membershipConflict ||
		team.peopleOutOfDate || team.restored || team.leftOut || team.unchecked) return;
	return workspace;
}

/** The ordinary workspace menu handles invites that would share anything else. */
export function agentInviteTarget(
	flows: TeamFlowsSnapshot,
	channels: TeamChannelsSnapshot,
	organization: string,
	key: ConversationKey | undefined,
	agentName: string,
) {
	const workspace = ownedAgentWorkspace(flows, channels, organization);
	const grants = organizationControls(channels.organizations.find((each) => each.id === organization)?.granted ?? []);
	const listed = channels.conversations.get(organization) ?? [];
	const channel = listed.length === 1 && inviteChannels(listed)[0];
	const empty = channel && !channel.placeNotice && channel.conversation.visibility === "private" &&
		channel.conversation.name === agentName && channel.conversation.lastSeq === 0;
	// Once the sole channel exists, the host withdraws channel creation.
	const ready = isQuestionWorkspace(flows, organization) && workspace?.members.length === 1 && workspace.members[0].you &&
		grants.invite && !flows.invites.get(organization)?.length && !flows.waiting.get(organization)?.length &&
		(listed.length === 0 ? grants.createChannel : empty);
	const target = ready && empty && channel.key === key ? channel.conversation.id : undefined;
	return { ready, target };
}

/** Only the host knows whether the single guest rule is enforced.
 * A shortcut left by an older version doesn't change an ordinary team. */
export function isQuestionWorkspace(flows: TeamFlowsSnapshot, organization: string): boolean {
	return flows.hosted.some((entry) => entry.id === organization && entry.agentQuestions);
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

/** One workspace on the Settings page: the one this app is in, and this
 * computer's hosting of it, either or both. */
export interface WorkspaceSettingsRow {
	id: string;
	name: string;
	joined?: TeamWorkspace;
	hosted?: TeamHostedWorkspace;
}

const byName = (a: { name: string }, b: { name: string }) =>
	a.name.localeCompare(b.name);

/** The workspaces this app is in, by name, each with this computer's hosting
 * of it; then any this computer hosts that this app is not in. */
export function workspaceSettingsRows(
	workspaces: readonly TeamWorkspace[],
	hosted: readonly TeamHostedWorkspace[],
): WorkspaceSettingsRow[] {
	const hostedById = new Map(hosted.map((each) => [each.id, each]));
	const joined = [...workspaces].sort(byName).map((workspace) => ({
		id: workspace.id,
		name: workspace.name,
		joined: workspace,
		hosted: hostedById.get(workspace.id),
	}));
	const joinedIds = new Set(workspaces.map((each) => each.id));
	const hostedOnly = hosted
		.filter((each) => !joinedIds.has(each.id))
		.sort(byName)
		.map((each) => ({ id: each.id, name: each.name, hosted: each }));
	return [...joined, ...hostedOnly];
}

/** What a row offers, from the log this app verified and this computer's
 * hosting. Managing others needs an owner whose keys this app signs with;
 * an owner may leave only while another owner remains (4.3); nothing in a
 * frozen workspace is taken but unfreezing and deleting it (11); freezing
 * and deleting need only to be the host computer, and unfreezing gives
 * back, so it needs an owner too (section 6). */
export function workspaceControls(row: WorkspaceSettingsRow) {
	const { joined, hosted } = row;
	const manages = joined?.role === "owner" && joined.manages;
	const frozen = hosted?.state === "frozen";
	const owners =
		joined?.members.filter((member) => member.role === "owner").length ?? 0;
	const soleOwner = joined?.role === "owner" && owners < 2;
	// Its people not read yet, nobody is known to be its only owner: neither
	// Leave nor what stands in for it shows until they are.
	const read = (joined?.members.length ?? 0) > 0;
	const needsOwner = read && soleOwner && !frozen && !hosted?.agentQuestions;
	return {
		removeMembers: manages && !frozen,
		leave: joined !== undefined && read && !soleOwner && !frozen,
		/** Why Leave is not offered to this person: no other owner remains. */
		soleOwner: needsOwner,
		/** The remedy beside it, where this app can sign an invite. */
		inviteOwner: needsOwner && manages,
		freeze: hosted?.state === "active",
		unfreeze: frozen && manages,
		delete: hosted !== undefined,
		/** This device can't manage it any more (founded at a server this
		 * computer no longer runs, or its host silent for a week): it may be
		 * forgotten here. */
		forget: joined?.stranded !== undefined,
		/** A workspace this computer hosts that this app did not make. */
		stranger: hosted !== undefined && !hosted.created,
	};
}

const ROLE_ORDER = ["owner", "member", "viewer"];

/** This person first, then owners, members and viewers, each by name. */
export function membersInOrder(members: readonly TeamMember[]): TeamMember[] {
	const rank = (member: TeamMember) =>
		member.you ? -1 : ROLE_ORDER.indexOf(member.role);
	return [...members].sort(
		(a, b) => rank(a) - rank(b) || a.displayName.localeCompare(b.displayName),
	);
}

/** A workspace-wide action on the Settings page: which control offers it,
 * its words, the question asked in place before it runs (none for one that
 * only gives back), and the port action it calls. */
export const WORKSPACE_ACTIONS = [
	{
		control: "unfreeze",
		label: "team.flows.settings.unfreeze",
		method: "unfreeze",
	},
	{
		control: "freeze",
		label: "team.flows.settings.freeze",
		question: "team.flows.settings.freezeQuestion",
		method: "freeze",
	},
	{
		control: "leave",
		label: "team.flows.settings.leave",
		question: "team.flows.settings.leaveQuestion",
		method: "leave",
	},
	{
		control: "delete",
		label: "team.flows.settings.delete",
		question: "team.flows.settings.deleteQuestion",
		method: "deleteHosted",
	},
	{
		control: "forget",
		label: "team.flows.settings.forget",
		question: "team.flows.settings.forgetQuestion",
		method: "forget",
	},
] as const;

/** The one thing a workspace's section asks in place before it runs: removing
 * a member, or one of `WORKSPACE_ACTIONS` that takes away. */
export type WorkspaceQuestion =
	| { remove: TeamMember }
	| {
			action: Extract<(typeof WORKSPACE_ACTIONS)[number], { question: string }>;
	  };

/** The question, if what it asks is still offered: a member still in and
 * still removable, an action still offered. One that no longer stands is
 * gone rather than answered. */
export function standingQuestion(
	row: WorkspaceSettingsRow,
	question: WorkspaceQuestion | undefined,
): WorkspaceQuestion | undefined {
	if (!question) return undefined;
	const controls = workspaceControls(row);
	const stands =
		"remove" in question
			? controls.removeMembers &&
				(row.joined?.members.some(
					(member) =>
						member.principal === question.remove.principal && !member.you,
				) ??
					false)
			: controls[question.action.control];
	return stands ? question : undefined;
}

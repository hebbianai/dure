// What the Channels view says when something did not go through: a
// delivery an agent did not get, a post the host refused or limited, and
// what a draft's mentions will not reach. Each is one row of a table keyed
// by the core's open names, so a new reason is a row, and a reason this
// build does not know still says something true.
import { t } from "@/lib/i18n";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { DELIVERY_LIMIT_MENU, DELIVERY_UNCONFIRMED, DELIVERY_WAITING } from "@/lib/team/deliveryWait";
import type {
	PrincipalId,
	TeamAgentLiveState,
	TeamChannelsSnapshot,
	TeamNotice,
	TeamOutcome,
} from "@/lib/team/teamModel";

/** The reason a request gets when its host could not be reached. */
const UNAVAILABLE = "unavailable";

import type { AgentDisplayState } from "@/lib/agents/agentStateModel";

/** A delivery's reason (a limit name, or what became of it) → its words.
 * The tables here are keyed by the host's words, so they are Maps: a plain
 * object would answer for `constructor` or `toString` too. */
const NOT_DELIVERED: ReadonlyMap<string, string> = new Map([
	["agent.incoming", "team.notDelivered.agentIncoming"],
	["agent.queued", "team.notDelivered.agentQueued"],
	["agent.step", "team.notDelivered.agentStep"],
	["agent.approval", "team.notDelivered.agentApproval"],
	["agent.question", "team.notDelivered.agentQuestion"],
	["conversation.agent_run", "team.notDelivered.agentRun"],
	["member.mentions", "team.notDelivered.memberMentions"],
	["agent.posts", "team.notDelivered.agentPosts"],
	["delivery.refused", "team.notDelivered.refused"],
	["delivery.expired", "team.notDelivered.expired"],
	[DELIVERY_WAITING, "team.notDelivered.waiting"],
	[DELIVERY_LIMIT_MENU, "team.notDelivered.limitMenu"],
	[DELIVERY_UNCONFIRMED, "team.notDelivered.unconfirmed"],
	// A first prompt its agent never got, by what the agent's Host says (#4363).
	["delivery.person_prompt", "team.notDelivered.personPrompt"],
	["delivery.agent_exited", "team.notDelivered.agentExited"],
	["delivery.write_failed", "team.notDelivered.writeFailed"],
]);

export function notDeliveredKey(reason: string): string {
	return NOT_DELIVERED.get(reason) ?? "team.notDelivered.other";
}

/** A refusal or limit the host answered a request with → its words. */
const NOTICE: ReadonlyMap<string, string> = new Map([
	["denied", "team.notice.denied"],
	["invalid_body.too_long", "team.notice.tooLong"],
	["too_many_mentions", "team.notice.tooManyMentions"],
	["files", "team.notice.noFiles"],
	["mention_outside", "team.notice.mentionOutside"],
	["member.mentions", "team.notice.memberMentions"],
	["conversation.posts", "team.notice.posting"],
	["unknown_message", "team.notice.unknownMessage"],
	["too_many_reactions", "team.notice.tooManyReactions"],
	["name_taken", "team.notice.nameTaken"],
	["invalid_name.invisible_character", "team.notice.nameInvisible"],
	["invalid_name.too_long", "team.notice.nameLong"],
	["invalid_file.no_bytes", "team.notice.fileEmpty"],
	["invalid_file.too_large", "team.notice.fileTooLarge"],
	["invalid_file.path", "team.notice.fileName"],
	["invalid_file.hidden_character", "team.notice.fileName"],
	["invalid_file.control_character", "team.notice.fileName"],
	["invalid_file.not_one_line", "team.notice.fileName"],
	["invalid_file.too_long", "team.notice.fileName"],
	["unknown_attachment", "team.notice.fileGone"],
	["too_many_attachments", "team.notice.tooManyFiles"],
	["member.storage", "team.notice.noRoom"],
	["disk_low", "team.notice.noRoom"],
	[UNAVAILABLE, "team.notice.unavailable"],
	// The workspace flows' reasons (`flows/flowsModel.ts` lists the app's own).
	["presence.cancelled", "team.notice.presenceCancelled"],
	["presence.failed", "team.notice.presenceFailed"],
	["presence.unavailable", "team.notice.presenceUnavailable"],
	["presence.unbound", "team.notice.presenceUnbound"],
	["link.malformed", "team.notice.linkMalformed"],
	["link.newer", "team.notice.linkNewer"],
	["link.held", "team.notice.linkHeld"],
	["link.spent", "team.notice.linkSpent"],
	["link.expired", "team.notice.inviteExpired"],
	["invite_expired", "team.notice.inviteExpired"],
	["invite_used", "team.notice.inviteUsed"],
	["join_refused", "team.notice.joinRefused"],
	["join.mismatch", "team.notice.joinMismatch"],
	["join.silent", "team.notice.joinSilent"],
	["join.cancelled", "team.notice.joinCancelled"],
	["commitment_mismatch", "team.notice.joinFailed"],
	["key_in_use", "team.notice.joinFailed"],
	["unknown_principal", "team.notice.joinGone"],
	["already_member", "team.notice.alreadyMember"],
	["invalid_entry.last_owner", "team.notice.lastOwner"],
	["display_name.digits", "team.notice.nameDigits"],
	["display_name.long", "team.notice.nameLong"],
	["invalid_invite.role", "team.notice.inviteRole"],
	["invalid_invite.conversations", "team.notice.inviteConversations"],
	["invalid_invite.expiry", "team.notice.inviteClock"],
	["organization.invites", "team.notice.openInvites"],
	["frozen", "team.notice.frozen"],
	["memory_holds", "team.notice.memoryHolds"],
	["not_sent", "team.notice.notSent"],
	["not_confirmed", "team.notice.notConfirmed"],
	["earlier_not_sent", "team.notice.earlierNotSent"],
	["kept_edit_closed", "team.notice.keptEditClosed"],
	["too_many_unsent", "team.notice.tooManyUnsent"],
	["not_an_owner", "team.notice.notAnOwner"],
	["already_taken_down", "team.notice.alreadyTakenDown"],
	["feature_missing", "team.notice.featureMissing"],
	["hosting.backend", "team.notice.hostingBackend"],
	["hosting.update", "team.notice.hostingUpdate"],
	["hosting.platform", "team.notice.hostingPlatform"],
	// This computer's hub, by why it did not do a hosting request.
	// The hub is not on: phones can't reach this computer, as for a route.
	["hosting.not_hosted", "team.notice.hostingRoute"],
	["hosting.broken", "team.notice.hostingHub"],
	["hosting.copied", "team.notice.hostingHub"],
	["hosting.unknown", "team.notice.hostingGone"],
	["hosting.route", "team.notice.hostingRoute"],
	["hosting.full", "team.notice.hostingFull"],
	["hosting.storage", "team.notice.hostingStorage"],
	["hosting.switch", "team.notice.hostingSwitch"],
	["hosting.switch_off", "team.notice.hostingSwitchOff"],
	["hosting.off", "team.notice.hostingOff"],
	// This computer's personal workspace (#2651).
	["secret.unsupported_lifetime", "team.secret.invalidTime"],
	["secret.invalid_input", "team.secret.invalidLabel"],
	["secret.settled_card", "team.secret.settled"],
	["secret.label_matches", "team.secret.labelMatches"],
	["secret.no_room", "team.secret.noRoom"],
	["secret.target_unavailable", "team.secret.targetUnavailable"],
	["secret.label_unavailable", "team.secret.labelUnavailable"],
	["secret.unknown", "team.secret.sendUnknown"],
	// What is kept on this computer for a project (#4625).
	["hosting.kept_store", "team.secret.keptUnreadable"],
	["hosting.kept_gone", "team.secret.keptGone"],
	["hosting.kept_moved", "team.secret.keptMoved"],
	["hosting.kept_long", "team.secret.keptLong"],
	["hosting.kept_taken", "team.secret.keptTaken"],
	["hosting.kept_label", "team.secret.keptInvalid"],
	["not_kept.kept_store", "team.secret.notKept"],
	["not_kept.kept_gone", "team.secret.notKept"],
	["not_kept.kept_long", "team.secret.notKeptLong"],
	["not_kept.kept_taken", "team.secret.notKeptTaken"],
	["not_kept.kept_label", "team.secret.notKeptInvalid"],
	["hosting.secret_not_sent", "team.notice.secretNotSent"],
	["hosting.personal_off", "team.notice.personalOff"],
	["hosting.personal_switch_off", "team.notice.personalSwitchOff"],
	// What a server of the person's could not do (#2825).
	["hosting.server_storage", "team.notice.serverStorage"],
	["hosting.server_update", "team.notice.serverUpdate"],
	["hosting.server_agent_unknown", "team.notice.serverAgentUnknown"],
	// A file on its way to either.
	["hosting.upload_busy", "team.notice.uploadBusy"],
	["hosting.upload_lost", "team.notice.uploadLost"],
	// Work writes to the terminal itself when no backend runs the agent.
	["terminal.draft", "agents.nativeChat.error.terminalDraft"],
	["terminal.attention_pending", "agents.nativeChat.error.attentionPending"],
	["terminal.changed", "agents.nativeChat.error.changed"],
	["terminal.ended", "work.conversation.terminalEnded"],
	["terminal.conversation_unknown", "agents.update.state.conversationUnknown"],
	["terminal.folder", "agents.chat.restoreFolder"],
	["terminal.host", "common.hostNotFound"],
	["terminal.unreachable", "workspace.healthReason.serverUnreached"],
	["terminal.end_unconfirmed", "terminal.recovery.sessionEndUnconfirmed"],
	["terminal.resume_failed", "work.side.about.resumeFailed"],
	["terminal.busy", "terminal.recovery.resumeBusy"],
	["terminal.held", "terminal.recovery.heldElsewhere"],
	["terminal.menu", "work.conversation.terminalMenu"],
	["terminal.refused", "agents.nativeChat.error.refused"],
	["terminal.unconfirmed", "work.conversation.terminalUnconfirmed"],
	["terminal.too_long", "work.conversation.terminalTooLong"],
	// What this computer's backend, as the home of its agents, would not do.
	["home.unknown_agent", "team.notice.agentUnknown"],
	["hosting.agent_unknown", "team.notice.agentUnknown"],
	["not_founded", "team.notice.notFounded"],
	["founding_unsettled", "team.notice.foundingUnsettled"],
]);

/** A reason whose words name a Settings page that puts it right: where
 * the notice can open it, the page's name is a link to it, in the same
 * sentence. */
export const NOTICE_LINKS: ReadonlyMap<
	string,
	{ key: string; link: string; page: "mobile" }
> = new Map([
	[
		"hosting.route",
		{
			key: "team.notice.hostingRouteLinked",
			link: "team.notice.hostingRouteSettings",
			page: "mobile",
		},
	],
	[
		"hosting.not_hosted",
		{
			key: "team.notice.hostingRouteLinked",
			link: "team.notice.hostingRouteSettings",
			page: "mobile",
		},
	],
]);

export function noticeKey(reason: string, profile?: string): string {
	if (reason === UNAVAILABLE && profile === LOCAL_BACKEND_PROFILE) return "team.notice.localUnavailable";
	return NOTICE.get(reason) ?? "team.notice.notDone";
}

/** Inline notices and timeline toasts give the same directions. */
export function noticeText(notice: TeamNotice, personalPage: "workspaces" | "appearance" | undefined): string {
	if (notice.reason === "terminal.resume_failed" && notice.startDetail) return notice.startDetail;
	const key = noticeKey(notice.reason, notice.profile);
	switch (key) {
		case "team.notice.personalOff":
			if (!personalPage) return t("team.notice.personalOffNoSwitch");
			return t(key, {
				page: t(personalPage === "workspaces" ? "team.flows.settings.title" : "settings.nav.appearance"),
			});
		case "team.notice.foundingUnsettled":
		case "team.notice.hostingOff":
			return t(key, { page: t("team.flows.settings.title") });
		case "team.notice.hostingRoute":
		case "team.notice.hostingHub":
			return t(key, { page: t("settings.nav.phone") });
		default:
			return t(key, { count: notice.count ?? 0 });
	}
}

/** Reasons that say what was asked is already so: told as done, not as a
 * failure. */
const ALREADY_DONE: ReadonlySet<string> = new Set(["already_taken_down"]);

export function noticeSaysDone(reason: string): boolean {
	return ALREADY_DONE.has(reason);
}

/** A request's outcome, with a source that threw, at once or later, read
 * as a host it could not reach: the view never meets a rejection. */
export async function settle<Taken extends object>(
	request: () => Promise<TeamOutcome<Taken>>,
): Promise<TeamOutcome<Taken>> {
	try {
		return await request();
	} catch {
		return { taken: false, notice: { reason: UNAVAILABLE } };
	}
}

/** What a draft's mentions will not reach, said before it is sent. */
export interface DraftWarning {
	agent: PrincipalId;
	key: string;
}

export function draftWarnings(
	snapshot: Pick<TeamChannelsSnapshot, "directory" | "viewer">,
	mentions: readonly PrincipalId[],
): DraftWarning[] {
	return mentions.flatMap((id) => {
		const agent = snapshot.directory.get(id);
		if (agent?.kind !== "agent") return [];
		const own = agent.owner === snapshot.viewer;
		if (agent.mentionableBy === "nobody" && !own)
			return [{ agent: id, key: "team.composer.warning.noMentions" }];
		if (agent.mentionableBy === "owner" && !own)
			return [{ agent: id, key: "team.composer.warning.ownerOnly" }];
		if (agent.state === "offline")
			return [{ agent: id, key: "team.composer.warning.offline" }];
		return [];
	});
}

/** An agent's live state as the one status mark draws it. */
const LIVE_DISPLAY: ReadonlyMap<string, AgentDisplayState> = new Map<
	TeamAgentLiveState,
	AgentDisplayState
>([
	["working", "working"],
	["waiting", "waiting"],
	["needs_owner", "blocked"],
	["offline", "exited"],
]);

export function agentDisplayState(
	state: TeamAgentLiveState | undefined,
): AgentDisplayState {
	return (state && LIVE_DISPLAY.get(state)) ?? "unknown";
}

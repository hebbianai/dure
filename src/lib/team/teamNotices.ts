// What the Channels view says when something did not go through: a
// delivery an agent did not get, a post the host refused or limited, and
// what a draft's mentions will not reach. Each is one row of a table keyed
// by the core's open names, so a new reason is a row, and a reason this
// build does not know still says something true.
import type {
	PrincipalId,
	TeamAgentLiveState,
	TeamChannelsSnapshot,
} from "@/lib/team/teamModel";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";

/** A delivery's reason (a limit name, or what became of it) → its words. */
const NOT_DELIVERED: Readonly<Record<string, string>> = {
	"agent.incoming": "team.notDelivered.agentIncoming",
	"agent.queued": "team.notDelivered.agentQueued",
	"conversation.agent_run": "team.notDelivered.agentRun",
	"member.mentions": "team.notDelivered.memberMentions",
	"agent.posts": "team.notDelivered.agentPosts",
	"delivery.refused": "team.notDelivered.refused",
	"delivery.expired": "team.notDelivered.expired",
};

export function notDeliveredKey(reason: string): string {
	return NOT_DELIVERED[reason] ?? "team.notDelivered.other";
}

/** A refusal or limit the host answered a post with → its words. */
const COMPOSER_NOTICE: Readonly<Record<string, string>> = {
	denied: "team.composer.notice.denied",
	"invalid_body.too_long": "team.composer.notice.tooLong",
	too_many_mentions: "team.composer.notice.tooManyMentions",
	mention_outside: "team.composer.notice.mentionOutside",
	"member.mentions": "team.composer.notice.memberMentions",
	"conversation.posts": "team.composer.notice.posting",
};

export function composerNoticeKey(reason: string): string {
	return COMPOSER_NOTICE[reason] ?? "team.composer.notice.notPosted";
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
		const agent = snapshot.directory[id];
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
const LIVE_DISPLAY: Readonly<Record<TeamAgentLiveState, AgentDisplayState>> = {
	working: "working",
	waiting: "waiting",
	needs_owner: "blocked",
	offline: "exited",
};

export function agentDisplayState(
	state: TeamAgentLiveState | undefined,
): AgentDisplayState {
	return (state && LIVE_DISPLAY[state]) ?? "unknown";
}

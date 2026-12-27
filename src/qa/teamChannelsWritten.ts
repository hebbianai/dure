// The Channels QA fixture as it is written (#1394): each conversation by its
// id, before `teamChannelsFixture.ts` keys it under its workspace, and the
// app's own agents and projects a scenario seeds.
import type {
	PrincipalId,
	TeamChannelsSnapshot,
	TeamListedConversation,
	TeamMessage,
	TeamMilestone,
	TeamMissingMessages,
	TeamRefusedChange,
	TeamUnsent,
} from "@/lib/team/teamModel";
import type { Agent, AgentActivity, Project } from "@/types";

/** This computer's agents and projects as the app holds them, which the
 * personal workspace offers (#2651). */
export interface TeamChannelsApp {
	agents: Agent[];
	projects: Project[];
	agentActivity: Record<string, AgentActivity>;
}

export type WrittenListed = Omit<TeamListedConversation, "key">;

/** A fixture as it is written here: by each conversation's id. */
export interface Written {
	snapshot: Omit<
		TeamChannelsSnapshot,
		"conversations" | "members" | "moreMembers" | "messages" | "milestones" | "missing" | "unsent" | "refused"
	> & {
		conversations: ReadonlyMap<string, readonly WrittenListed[]>;
		members: ReadonlyMap<string, readonly PrincipalId[]>;
		messages: ReadonlyMap<string, readonly TeamMessage[]>;
		milestones: ReadonlyMap<string, readonly TeamMilestone[]>;
		missing?: ReadonlyMap<string, readonly TeamMissingMessages[]>;
		unsent?: ReadonlyMap<string, readonly TeamUnsent[]>;
		refused?: ReadonlyMap<string, readonly TeamRefusedChange[]>;
	};
	start?: { organization: string; conversation?: string };
	app?: TeamChannelsApp;
}

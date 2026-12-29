// The Channels QA fixture as it is written (#1394): each conversation by its
// id, before `teamChannelsFixture.ts` keys it under its workspace.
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
}

import {
	type AgentReadFacts,
	isAgentUnread,
} from "@/lib/agents/agentAttentionStore";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import {
	type AgentDisplayState,
	presentedAgentDisplayState,
	type RestingAfterFailure,
	shownAgentState,
} from "@/lib/agents/agentStateModel";
import type { ProviderConversationRecord } from "@/lib/agents/providerConversationDiscovery";
import { pathBasename } from "@/lib/files/paths";
import { t } from "@/lib/i18n";
import { projectIndexFor } from "@/lib/spaces/projectIndex";
import { compareUnopenedAgents } from "@/lib/spaces/spacesDisplay";
import {
	matchesSpacesQuery,
	unopenedAgentSearchParts,
} from "@/lib/spaces/spacesSearch";
import {
	resolveUnopenedAgentPresentation,
	type UnopenedAgentConversationIndex,
	unopenedAgentConversation,
} from "@/lib/spaces/unopenedAgentPresentation";
import {
	type HiddenUnopenedAgent,
	isUnopenedAgentHidden,
} from "@/lib/spaces/unopenedAgentVisibility";
import type { Agent, AgentActivity, Project, SshHostConfig } from "@/types";

/** One row of the unopened-agent queue, as the Spaces pane draws it. */
export interface UnopenedAgentRow {
	readonly agent: Agent;
	readonly displayName: string;
	/** The stable agent name, reserved for sorting; the display name may be
	 * a conversation title that changes. */
	readonly sortName: string;
	readonly conversation: ProviderConversationRecord | undefined;
	readonly state: AgentDisplayState;
	readonly unread: boolean;
	readonly projectName: string;
	readonly repositoryId: string;
	/** The server it runs on, where its repository has copies on others. */
	readonly computer?: string;
	/** The repository head row above names the project; the info line keeps
	 * only the branch (same rule as the open rows). */
	readonly detail: string;
}

export interface UnopenedAgentRowsInput extends AgentReadFacts {
	/** Registered agents with no open pane, hidden panes already excluded. */
	readonly candidates: readonly Agent[];
	readonly projects: readonly Project[];
	readonly sshHosts: readonly Pick<SshHostConfig, "id" | "name">[];
	readonly conversationIndex: UnopenedAgentConversationIndex;
	readonly activity: Readonly<Record<string, AgentActivity>>;
	readonly displayStates: Readonly<Record<string, AgentDisplayState>>;
	/** Those whose request is still their lead's to answer read as at work. */
	readonly waitsForLead: Readonly<Record<string, true>>;
	/** Those that rest after a failed turn read as failed (or limit). */
	readonly restingAfterFailure: Readonly<Record<string, RestingAfterFailure>>;
	readonly episodes: Readonly<Record<string, number>>;
	/** Already normalized by normalizeSpacesQuery. */
	readonly normalizedQuery: string;
	/** Rows the user hid, with the episode observed at hide time. */
	readonly hidden: readonly HiddenUnopenedAgent[];
}

/** The unopened queue the Spaces pane shows: which candidates are visible,
 * how each is presented, in what order, and how many search matches the user
 * has hidden. Attention events (episodes, read marks) legitimately recompute this,
 * so per-candidate work stays O(1): shared project/conversation indexes
 * instead of array scans. */
export function unopenedAgentRows(input: UnopenedAgentRowsInput): {
	readonly visible: readonly UnopenedAgentRow[];
	readonly hiddenCount: number;
} {
	const index = projectIndexFor(input.projects);
	const rows = input.candidates
		.map((agent): UnopenedAgentRow => {
			const project = index.byId.get(agent.projectId);
			const repositoryId = index.repositoryId(agent.projectId);
			const projectName =
				index.byId.get(repositoryId)?.name ?? pathBasename(agent.worktreePath);
			const conversation = unopenedAgentConversation(
				input.conversationIndex,
				agent,
				project,
			);
			return {
				agent,
				displayName: resolveUnopenedAgentPresentation({ agent, conversation })
					.title,
				sortName: agentDisplayName(agent),
				conversation,
				state: input.waitsForLead[agent.id]
					? "waiting"
					: shownAgentState(
							presentedAgentDisplayState(
								input.displayStates[agent.id],
								input.activity[agent.id],
							),
							input.restingAfterFailure[agent.id],
						),
				unread: isAgentUnread(input, agent.id),
				projectName,
				repositoryId,
				computer:
					project?.sshHostId && index.onSeveralComputers(project.id)
						? (input.sshHosts.find(({ id }) => id === project.sshHostId)
								?.name ?? t("common.remote"))
						: undefined,
				detail: agent.branch ?? "",
			};
		})
		.filter(({ agent, displayName, projectName }) =>
			matchesSpacesQuery(
				input.normalizedQuery,
				unopenedAgentSearchParts({
					displayName,
					name: agent.name,
					provider: agent.provider,
					projectName,
					worktreePath: agent.worktreePath,
					branch: agent.branch,
				}),
			),
		);
	// A hidden row returns on its own once a newer attention episode than the
	// one observed at hide time arrives.
	const orderOf = ({ agent, unread, state, sortName }: (typeof rows)[number]) => ({
		unread,
		// While its lead may still answer, the row keeps its place among those at work.
		state: input.waitsForLead[agent.id] ? ("working" as const) : state,
		name: sortName,
	});
	const visible = rows
		.filter(
			({ agent }) =>
				!isUnopenedAgentHidden(
					{ id: agent.id, episode: input.episodes[agent.id] ?? 0 },
					input.hidden,
				),
		)
		.sort((a, b) => compareUnopenedAgents(orderOf(a), orderOf(b)));
	return { visible, hiddenCount: rows.length - visible.length };
}

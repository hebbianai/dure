// The agents this computer's backend runs, as the personal workspace (#2651)
// knows them and offers them: those of the app's projects on this computer.
// An SSH project's agents run on that server's backend, and agents on other
// backends stay out of version 1, so they are never offered here.
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import type { KnownAgent } from "@/lib/team/client/personalTeamClient";
import type { TeamAgentLiveState } from "@/lib/team/teamModel";
import type { Agent, AgentActivity, Project } from "@/types";

/** One agent of this backend, with what its row shows. */
export interface LocalAgent extends KnownAgent {
	provider: Agent["provider"];
	state?: TeamAgentLiveState;
	/** Its runtime is up now. */
	running: boolean;
	/** No other agent started it. */
	lead: boolean;
}

const LIVE: Record<AgentActivity, TeamAgentLiveState> = {
	connecting: "working",
	working: "working",
	waiting: "waiting",
	exited: "offline",
};

export interface LocalAgentFacts {
	agents: readonly Agent[];
	projects: readonly Pick<Project, "id" | "kind">[];
	agentActivity: Readonly<Partial<Record<string, AgentActivity>>>;
}

/** The agents of this computer's projects, as the app holds them now. */
export function localAgents({ agents, projects, agentActivity }: LocalAgentFacts): LocalAgent[] {
	const here = new Set(projects.filter((project) => project.kind === "local").map((project) => project.id));
	return agents
		.filter((agent) => here.has(agent.projectId))
		.map((agent) => {
			const activity = agentActivity[agent.id];
			return {
				id: agent.id,
				name: agentDisplayName(agent),
				provider: agent.provider,
				...(activity ? { state: LIVE[activity] } : {}),
				running: activity !== undefined && activity !== "exited",
				lead: agent.runParent === undefined,
			};
		});
}

/** In the order they are offered: the leads that run now first, then the
 * other agents that run, then the leads that don't, then the rest; by name
 * within each. */
export function offeredInOrder(agents: readonly LocalAgent[]): LocalAgent[] {
	const rank = (agent: LocalAgent) => (agent.running ? 0 : 2) + (agent.lead ? 0 : 1);
	return [...agents].sort((a, b) => rank(a) - rank(b) || a.name.localeCompare(b.name));
}

/** The ones offered as chosen at first: the leads that run now. */
export function chosenAtFirst(agents: readonly LocalAgent[]): Set<string> {
	return new Set(agents.filter((agent) => agent.running && agent.lead).map((agent) => agent.id));
}

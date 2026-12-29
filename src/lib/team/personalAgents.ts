// Names for chat alerts come from this computer's projects. An SSH
// project's agents belong to the server's backend.
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import { agentTitle } from "@/lib/agents/agentTitle";
import { subscribeConversationPresentation } from "@/lib/agents/chat/conversationPresentationState";
import type { KnownAgent } from "@/lib/team/client/personalTeamClient";
import type { TeamAgentLiveState } from "@/lib/team/teamModel";
import { type AppState, useStore } from "@/store";
import type { Agent, AgentActivity, Project } from "@/types";

const LIVE: Record<AgentActivity, TeamAgentLiveState> = {
	connecting: "working",
	working: "working",
	waiting: "waiting",
	exited: "offline",
};

/** With the titles that name each agent (`agentTitle`). */
interface LocalAgentFacts extends Pick<AppState, "sessionTitle" | "sessionCwd"> {
	agents: readonly Agent[];
	projects: readonly Pick<Project, "id" | "kind">[];
	agentActivity: Readonly<Partial<Record<string, AgentActivity>>>;
}

/** The agents of this computer's projects, as the app holds them now, each
 * named as its pane names it. Its handle stays made of the name Dure or the
 * person gave it: messages keep the handles they mention, and a title
 * changes. */
export function localAgents(facts: LocalAgentFacts = useStore.getState()): KnownAgent[] {
	const { agents, projects, agentActivity } = facts;
	const here = new Set(projects.filter((project) => project.kind === "local").map((project) => project.id));
	return agents
		.filter((agent) => here.has(agent.projectId))
		.map((agent) => {
			const activity = agentActivity[agent.id];
			const state = activity && LIVE[activity];
			return {
				id: agent.id,
				name: agentTitle(agent, facts),
				handle: agentDisplayName(agent),
				provider: agent.provider,
				...(state ? { state } : {}),
			};
		});
}

/** How often this computer's agents may be named anew: titles come one
 * after another as terminals open, and a provider tells of its conversation
 * every few seconds whether or not its title changed. */
const NAMES_EVERY_MS = 1_000;

/** Calls `changed` a while after one of this computer's agents may be named
 * otherwise, when it is: their names are read once then, however much came
 * meanwhile. Returns how it stops. A provider's conversation title is kept
 * outside the store, so its titles are followed too. */
export function onLocalAgentNames(changed: () => void, everyMs = NAMES_EVERY_MS): () => void {
	const localNames = () =>
		localAgents()
			.map(({ id, name, handle }) => `${id}\t${name}\t${handle}`)
			.join("\n");
	let names = localNames();
	let timer: ReturnType<typeof setTimeout> | undefined;
	const check = () => {
		timer ??= setTimeout(() => {
			timer = undefined;
			const now = localNames();
			if (now === names) return;
			names = now;
			changed();
		}, everyMs);
	};
	const stopStore = useStore.subscribe((state, before) => {
		if (
			state.agents !== before.agents ||
			state.projects !== before.projects ||
			state.sessionTitle !== before.sessionTitle ||
			state.sessionCwd !== before.sessionCwd
		)
			check();
	});
	const stopTitles = subscribeConversationPresentation(check);
	return () => {
		clearTimeout(timer);
		stopStore();
		stopTitles();
	};
}

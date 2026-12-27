// This computer's agents for the personal workspace (#2651), as the app
// holds them: the one place the team components read them from the store.
import { useMemo, useSyncExternalStore } from "react";
import {
	conversationPresentationRevision,
	subscribeConversationPresentation,
} from "@/lib/agents/chat/conversationPresentationState";
import { agentRelationsOfState } from "@/lib/agents/relations/agentRelationFacts";
import { type LocalAgent, liveState, localAgents, offeredInOrder } from "@/lib/team/personalAgents";
import type { TeamAgentLiveState, TeamPrincipal } from "@/lib/team/teamModel";
import { useStore } from "@/store";

/** This computer's agents as the app holds them when it is asked. */
export function currentLocalAgents(): LocalAgent[] {
	const state = useStore.getState();
	return localAgents({ ...state, relations: agentRelationsOfState(state) });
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
		currentLocalAgents()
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

/** This computer's agents in the order they are offered, but those in
 * `except`, by their ids here; kept current, their titles too. */
export function useOfferedAgents(except?: ReadonlySet<string>): LocalAgent[] {
	const agents = useStore((state) => state.agents);
	const projects = useStore((state) => state.projects);
	const agentActivity = useStore((state) => state.agentActivity);
	const sessionTitle = useStore((state) => state.sessionTitle);
	const sessionCwd = useStore((state) => state.sessionCwd);
	const relations = useStore(agentRelationsOfState);
	const titles = useSyncExternalStore(
		subscribeConversationPresentation,
		conversationPresentationRevision,
		conversationPresentationRevision,
	);
	return useMemo(
		() =>
			offeredInOrder(
				localAgents({ agents, projects, agentActivity, relations, sessionTitle, sessionCwd }).filter(
					(agent) => !except?.has(agent.id),
				),
			),
		[agents, projects, agentActivity, relations, sessionTitle, sessionCwd, titles, except],
	);
}

/** What an agent in a workspace is doing now: the app's own word where it
 * holds that agent's runtime, which a workspace's people answer only copies
 * when it is read; else what the workspace said. */
export function useAgentState(principal: TeamPrincipal | undefined): TeamAgentLiveState | undefined {
	const id = principal?.kind === "agent" ? principal.agentId : undefined;
	const live = useStore((state) => (id === undefined ? undefined : liveState(state.agentActivity[id])));
	return live ?? (principal?.kind === "agent" ? principal.state : undefined);
}

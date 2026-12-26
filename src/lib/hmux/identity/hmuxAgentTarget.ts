import { agentTargetBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { PaneCommandError } from "@/lib/workspace/pane/paneCommandError";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import {
	agentInProjectNamed,
	agentNameKey,
	parseAgentNameQuery,
	uniqueAgentMatch,
} from "@/lib/agents/agentNameQuery";
import {
	bindingForAgent,
	type HmuxManagedPaneBindingV1,
	type HmuxStandalonePaneBindingV1,
	type RemoteHmuxManagedPaneBindingV1,
	type RemoteHmuxStandalonePaneBindingV1,
} from "@/lib/terminal/terminalBinding";
import { useStore } from "@/store";
import type { Agent } from "@/types";

export type HmuxAgentBinding =
	| HmuxManagedPaneBindingV1
	| HmuxStandalonePaneBindingV1
	| RemoteHmuxManagedPaneBindingV1
	| RemoteHmuxStandalonePaneBindingV1;

export interface HmuxAgentTarget {
	agent: Agent;
	binding: HmuxAgentBinding;
}

export function requireHmuxAgentBinding(agent: Agent): HmuxAgentBinding {
	const binding = bindingForAgent(agent, useStore.getState().projects);
	if (
		(binding?.runtime !== "hmux_managed_v1" &&
			binding?.runtime !== "hmux_standalone_v1") ||
		(binding.source === "local" && binding.hostId !== "local") ||
		binding.sessionId !== agent.sessionId
	) {
		throw new PaneCommandError(
			"invalid_request",
			`agent ${agent.name} is not bound to a controllable Hmux session`,
		);
	}
	return binding;
}

export function resolveHmuxAgentTarget(name: string): HmuxAgentTarget {
	const agent = resolveAgentByName(name);
	return {
		agent,
		binding: requireHmuxAgentBinding(agent),
	};
}

/** Batch removal never falls back to a name or Session with the same spelling. */
export function resolveExactAgent(
	agentId: string,
	backendProfileId?: string,
): Agent {
	const { agents, projects } = useStore.getState();
	const matches = agents.filter((agent) => {
		if (agent.id !== agentId) return false;
		// Canonical removal uses the spawn route even after the runtime ends.
		const owner =
			agent.canonicalSpawn?.backendProfileId ??
			agentTargetBackendProfileId(agent, projects);
		return backendProfileId === undefined || owner === backendProfileId;
	});
	return uniqueAgentMatch(matches, "Agent ID", agentId);
}

export function resolveAgentByName(name: string): Agent {
	const { query, projectName, agentName } = parseAgentNameQuery(name);
	const state = useStore.getState();
	const byId = state.agents.filter(
		(agent) => agent.id === query || agent.sessionId === query,
	);
	const called = (words: string) => {
		const key = agentNameKey(words);
		return state.agents.filter(
			(agent) =>
				agentNameKey(agent.name) === key ||
				agentNameKey(agentDisplayName(agent)) === key,
		);
	};
	// A name in plain words can hold a slash: the whole one comes first, as
	// the CLI's matchingAgents reads it.
	let matches = byId.length ? byId : called(query);
	if (matches.length === 0 && projectName) {
		matches = called(agentName).filter((agent) =>
			agentInProjectNamed(agent, projectName, state.projects),
		);
	}
	return uniqueAgentMatch(matches, "Hmux agent", query);
}

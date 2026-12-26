// Store target resolution and projection validation for backend runtime
// transitions, matching both backend profile and agent ID so two hosts sharing
// an agent ID never read or mutate each other's record.
import {
	AmbiguousAgentRuntimeTargetError,
	agentManagerBackendProfileId,
	agentTargetBackendProfileId,
	resolveBackendAgentTarget,
} from "@/lib/agents/agentBackendProfile";
import {
	agentRuntimeTransitionBackendProfileId,
	agentRuntimeTransitionRoute,
	assertAgentRuntimeProjectionContext,
	resolveAgentRuntimeProjectionProject,
} from "@/lib/agents/agentRuntimeProfileSwitch";
import type { DureAgentRuntimeProjectionContextV1 } from "@/lib/ipc/dureAgentRuntime";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { useStore } from "@/store";
import type { Agent } from "@/types";

type ObservedRuntime = Parameters<typeof validateAgentRuntimeProjection>[1] & {
	readonly state: string;
};

export function resolveTargetAgent(agentId: string, backendProfileId?: string) {
	const state = useStore.getState();
	const resolved = resolveBackendAgentTarget(
		state.agents,
		state.projects,
		agentId,
		backendProfileId,
	);
	if (resolved.kind === "missing") {
		throw new Error("client_agent_runtime_transition_missing");
	}
	if (resolved.kind === "ambiguous") {
		throw new AmbiguousAgentRuntimeTargetError();
	}
	return resolved.agent;
}

/** The backend an Agent names itself while this window has no project of it
 * (#3926, #4225), and a check that a later record of it still names that one,
 * as a Chat or as a Terminal, and that this window can show what that one
 * just answered. An SSH binding that records no backend is refused: the
 * window's selection would only be a guess. */
export function backendNamedWithoutProject(agent: Agent) {
	const hasProject = useStore
		.getState()
		.projects.some((candidate) => candidate.id === agent.projectId);
	const profileId = hasProject
		? undefined
		: agentRuntimeTransitionBackendProfileId(agent, undefined);
	if (
		!hasProject &&
		agent.runtimeBinding?.source === "ssh" &&
		agentManagerBackendProfileId(agent) === undefined
	)
		throw new Error("client_agent_runtime_transition_conflict");
	const assertStillNamed = (current: Agent, observed?: ObservedRuntime) => {
		if (profileId === undefined) return;
		if (agentManagerBackendProfileId(current) !== profileId)
			throw new Error("client_agent_runtime_transition_conflict");
		if (observed) assertShowableWithoutProject(current.id, observed, profileId);
	};
	return { profileId, assertStillNamed };
}

/** Refuses what a backend answered about a Terminal, when this window has no
 * project of the Agent and so could not move its pane to the result (#4225).
 * Callers ask before they write there. With a project, the projection decides
 * afterwards, as before. So it does for a Chat: its page follows its
 * conversation, which a wake leaves as it is. */
export function assertShowableWithoutProject(
	agentId: string,
	observed: ObservedRuntime,
	backendProfileId: string,
) {
	const { agents, projects } = useStore.getState();
	const withoutProject = agents.filter(
		(agent) =>
			agent.id === agentId &&
			agent.interactionProfile === undefined &&
			agentTargetBackendProfileId(agent, projects) === backendProfileId &&
			!projects.some((candidate) => candidate.id === agent.projectId),
	);
	if (withoutProject.length === 0) return;
	// An Agent a Run or a delegation started was registered under the project
	// of its own backend, which this window can't compare before the write. Any
	// other one gets its identity from the adoption, made from this record.
	if (
		observed.state === "unmanaged" &&
		withoutProject.some(
			(agent) => agent.canonicalSpawn || agent.workflowDispatch,
		)
	)
		throw new Error("client_agent_runtime_transition_conflict");
	validateAgentRuntimeProjection(agentId, observed, backendProfileId);
}

/** The one Agent a reader asks for, when there is one: two computers can each
 * have an Agent with the same ID (#4171). */
export function findTargetAgent({
	agentId,
	backendProfileId,
}: {
	readonly agentId: string;
	readonly backendProfileId: string;
}): Agent | undefined {
	const { agents, projects } = useStore.getState();
	const target = resolveBackendAgentTarget(
		agents,
		projects,
		agentId,
		backendProfileId,
	);
	return target.kind === "match" ? target.agent : undefined;
}

/** Whether this computer's deferred queue may hold a change for `agent`. The
 * queue is keyed by agent ID and belongs to a local terminal, so it takes
 * neither another computer's agent nor an ID two computers' agents share. */
export function deferredQueueTakes(agent: Agent): boolean {
	if (agent.runtimeBinding?.source !== "local") return false;
	const sameId = useStore
		.getState()
		.agents.filter((candidate) => candidate.id === agent.id);
	return sameId.length === 1 && sameId[0].sessionId === agent.sessionId;
}

export function getAgentRuntimeRouteKey(
	agentId: string,
	backendProfileId?: string,
) {
	const state = useStore.getState();
	const resolved = resolveBackendAgentTarget(
		state.agents,
		state.projects,
		agentId,
		backendProfileId,
	);
	if (resolved.kind === "missing") return undefined;
	if (resolved.kind === "ambiguous") {
		throw new AmbiguousAgentRuntimeTargetError();
	}
	const agent = resolved.agent;
	const project = state.projects.find(
		(candidate) => candidate.id === agent.projectId,
	);
	return agentRuntimeTransitionRoute(agent, project)?.key;
}

export function currentCredentialActionContext(
	agentId: string,
	backendProfileId?: string,
) {
	const state = useStore.getState();
	const resolved = resolveBackendAgentTarget(
		state.agents,
		state.projects,
		agentId,
		backendProfileId,
	);
	return {
		agent: resolved.kind === "match" ? resolved.agent : undefined,
		accounts: state.accounts,
	};
}

export function validateAgentRuntimeProjection(
	agentId: string,
	observation: {
		readonly routeAuthority: DureBackendRouteAuthorityV1;
		readonly projectionContext?: DureAgentRuntimeProjectionContextV1;
	},
	backendProfileId?: string,
) {
	const projectionContext = observation.projectionContext;
	if (!projectionContext) return;
	const state = useStore.getState();
	const resolved = resolveBackendAgentTarget(
		state.agents,
		state.projects,
		agentId,
		backendProfileId,
	);
	const agent = resolved.kind === "match" ? resolved.agent : undefined;
	const project = agent
		? resolveAgentRuntimeProjectionProject(
				agent,
				state.projects,
				projectionContext,
				observation.routeAuthority,
				state.sshHosts,
			)
		: undefined;
	if (!agent || !project) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	assertAgentRuntimeProjectionContext(agent, project, {
		projectionContext,
		routeAuthority: observation.routeAuthority,
		sshHosts: state.sshHosts,
		followsProviderMove: true,
	});
}

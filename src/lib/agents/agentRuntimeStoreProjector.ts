import {
	AmbiguousAgentRuntimeTargetError,
	resolveBackendAgentTarget,
} from "@/lib/agents/agentBackendProfile";
import { sameAgentRuntimeAtRest } from "@/lib/agents/agentRuntimeAtRest";
import {
	type AgentRuntimeLaunchPresentation,
	projectAgentRuntimeLaunchPresentation,
} from "@/lib/agents/agentRuntimeLaunchPresentation";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import {
	type AgentRuntimeActionProjectionV1,
	projectRuntimeTransition,
	resolveAgentRuntimeProjectionProject,
} from "@/lib/agents/agentRuntimeProfileSwitch";
import { agentRuntimeTransitionStatePatch } from "@/lib/agents/agentRuntimeStoreProjection";
import type { AgentRuntimeAtRestV1 } from "@/lib/ipc/dureAgentRuntime";
import { useStore } from "@/store";

function resolveProjectedAgent(
	snapshot: ReturnType<typeof useStore.getState>,
	agentId: string,
	transition: AgentRuntimeActionProjectionV1,
	backendProfileId?: string,
) {
	const byId = snapshot.agents.filter((agent) => agent.id === agentId);
	if (byId.length === 0) {
		throw new Error("client_agent_runtime_transition_missing");
	}
	const effectiveProfileId =
		backendProfileId ??
		(byId.length > 1 ? transition.backendProfileId : undefined);
	const resolved = resolveBackendAgentTarget(
		snapshot.agents,
		snapshot.projects,
		agentId,
		effectiveProfileId,
	);
	if (resolved.kind === "missing") {
		throw new Error("client_agent_runtime_transition_missing");
	}
	if (resolved.kind === "ambiguous") {
		throw new AmbiguousAgentRuntimeTargetError();
	}
	return resolved.agent;
}

/** Commits one complete backend runtime snapshot into the sole IDE Agent
 * projection path. Explicit actions and lifecycle recovery share this writer
 * so credentials, launch controls, and retired terminal records cannot drift. */
export function projectAgentRuntimeTransition(
	agentId: string,
	transition: AgentRuntimeActionProjectionV1,
	backendProfileId?: string,
): AgentRuntimeLaunchPresentation {
	const snapshot = useStore.getState();
	const current = resolveProjectedAgent(
		snapshot,
		agentId,
		transition,
		backendProfileId,
	);
	const currentLaunchPresentation =
		snapshot.agentRuntimeLaunchPresentation[agentId];
	const projectionContext =
		"projectionContext" in transition
			? transition.projectionContext
			: undefined;
	const project = projectionContext
		? resolveAgentRuntimeProjectionProject(
				current,
				snapshot.projects,
				projectionContext,
				transition.routeAuthority,
				snapshot.sshHosts,
			)
		: snapshot.projects.find((candidate) => candidate.id === current.projectId);
	const projected = projectRuntimeTransition(
		current,
		transition,
		transition.backendProfileId,
		project,
		projectionContext
			? {
					projectionContext,
					routeAuthority: transition.routeAuthority,
					sshHosts: snapshot.sshHosts,
				}
			: undefined,
	);
	const patch = agentRuntimeTransitionStatePatch(
		snapshot,
		current,
		projected,
		transition,
	);
	if (!patch.agents) return currentLaunchPresentation;
	let projectionError: Error | undefined;
	useStore.setState((state) => {
		try {
			if (
				resolveProjectedAgent(state, agentId, transition, backendProfileId) !==
				current
			) {
				projectionError = new Error("client_agent_runtime_transition_conflict");
				return {};
			}
		} catch (error) {
			projectionError =
				error instanceof Error
					? error
					: new Error("client_agent_runtime_transition_conflict");
			return {};
		}
		return patch;
	});
	if (projectionError) throw projectionError;
	return {
		ownerKey: agentRuntimePresentationOwnerKey(projected),
		routeAuthority: transition.routeAuthority,
		selectionRevision: transition.selectionRevision,
		launchSelection: transition.launchSelection,
	};
}

/** Writes the change an agent's backend keeps for the agent's rest (#3902),
 * or that it keeps none, where nothing else of the runtime changed: from the
 * answer to a request that asked to wait, and from a read of the projection
 * that names the runtime this window already shows. That read also says
 * what the agent `runsWith`: a waiting change is drawn over it, and a pane
 * reads a terminal agent's settings from nowhere else. An agent this window
 * does not show, or shows on another backend, is left alone. */
export function projectAgentRuntimeAtRest(
	agentId: string,
	atRest: AgentRuntimeAtRestV1 | undefined,
	backendProfileId?: string,
	runsWith?: Omit<AgentRuntimeLaunchPresentation, "ownerKey">,
): void {
	useStore.setState((state) => {
		const resolved = resolveBackendAgentTarget(
			state.agents,
			state.projects,
			agentId,
			backendProfileId,
		);
		if (resolved.kind !== "match") return {};
		const current = resolved.agent;
		const shown = state.agentRuntimeLaunchPresentation[agentId];
		const launch =
			(atRest || runsWith?.pendingNativeRehost || shown?.pendingNativeRehost ||
				runsWith?.resumeFromPreference || shown?.resumeFromPreference) && runsWith
				? projectAgentRuntimeLaunchPresentation(shown, {
						ownerKey: agentRuntimePresentationOwnerKey(current),
						routeAuthority: runsWith.routeAuthority,
						selectionRevision: runsWith.selectionRevision,
						launchSelection: runsWith.launchSelection,
						pendingNativeRehost: runsWith.pendingNativeRehost,
						resumeFromPreference: runsWith.resumeFromPreference,
					})
				: shown;
		const same = sameAgentRuntimeAtRest(current.atRest, atRest);
		if (same && launch === shown) return {};
		return {
			...(!same && {
				agents: state.agents.map((agent) =>
					agent === current ? { ...agent, atRest } : agent,
				),
			}),
			...(launch &&
				launch !== shown && {
					agentRuntimeLaunchPresentation: {
						...state.agentRuntimeLaunchPresentation,
						[agentId]: launch,
					},
				}),
		};
	});
}

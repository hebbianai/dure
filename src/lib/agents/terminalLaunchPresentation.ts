import { useEffect } from "react";
import { managedBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { hostTurnRuns } from "@/lib/agents/agentStateModel";
import { sameHmuxManagedGeneration } from "@/lib/hmux/identity/hmuxManagedGeneration";
import { hostTurnMoved } from "@/lib/sessions/runtime/hostTurnActivity";
import type { DureAgentRuntimeProjectionInspectResultV1 } from "@/lib/ipc/dureAgentRuntime";
import { observeRuntimeConvergence } from "@/lib/agents/agentRuntimeConvergence";
import {
	type AgentRuntimeLaunchPresentation,
	nativeRehostApplying,
	projectAgentRuntimeLaunchPresentation,
} from "@/lib/agents/agentRuntimeLaunchPresentation";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { inspectAgentRuntimeProjection } from "@/lib/agents/agentRuntimeProjectionInspection";
import { useStore } from "@/store";
import type { Agent } from "@/types";

export function useNativeRehostApplying(target: Agent | string | undefined) {
	return useStore((state) => {
		const agent = typeof target === "string"
			? state.agents.find((one) => one.id === target)
			: target;
		return !!agent && nativeRehostApplying(agent, state.agentRuntimeLaunchPresentation[agent.id]);
	});
}

/** An automatic answer belongs only to this terminal generation. */
export function useResumeFromPreference(agent: Agent | undefined) {
	const receipt = useStore(({ agentRuntimeLaunchPresentation }) => {
		const shown = agent && agentRuntimeLaunchPresentation[agent.id];
		return agent && shown?.resumeFromPreference && shown.ownerKey === agentRuntimePresentationOwnerKey(agent)
			? shown : undefined;
	});
	const sessionId = receipt && agent?.sessionId;
	const agentId = receipt && agent?.id;
	const waiting = useStore(({ sessionAgentRuntimeState }) =>
		sessionId && sessionAgentRuntimeState[sessionId]?.inputReason === "resume_choice");
	// The Host's live state can arrive before a fresh projection. Retire
	// this receipt even if a turn starts and ends between two renders.
	useEffect(() => {
		if (!receipt || !sessionId || !agentId) return;
		const expire = (state: ReturnType<typeof useStore.getState>, previous = state) => {
			const now = state.sessionAgentRuntimeState[sessionId];
			if (now && state.agentRuntimeLaunchPresentation[agentId] === receipt &&
				(hostTurnRuns(now) || hostTurnMoved(previous.sessionAgentRuntimeState[sessionId], now))) {
				recordAgentLaunchPresentation(agentId, { ...receipt, resumeFromPreference: undefined });
			}
		};
		expire(useStore.getState());
		return useStore.subscribe(expire);
	}, [receipt, sessionId, agentId]);
	return waiting ? undefined : receipt?.resumeFromPreference;
}

/** Reads of a runtime that is still changing before this one gives up. */
const READ_LIMIT = 8;

/** Records an Agent's launch settings alone, in the order the backend
 * committed them: nothing else of the Agent moves. */
export function recordAgentLaunchPresentation(
	agentId: string,
	incoming: AgentRuntimeLaunchPresentation,
): void {
	useStore.setState((state) => {
		const current = state.agentRuntimeLaunchPresentation[agentId];
		const next = projectAgentRuntimeLaunchPresentation(current, incoming);
		return next === current
			? state
			: {
					agentRuntimeLaunchPresentation: {
						...state.agentRuntimeLaunchPresentation,
						[agentId]: next,
					},
				};
	});
}

/** Reads the launch settings a terminal Agent runs with from its backend and
 * records them for every surface of this window. A runtime that moved on
 * meanwhile records nothing: its successor is read in its own turn. Rejects
 * where the backend can't be read. */
export async function readTerminalLaunchPresentation(
	source: { readonly agentId: string; readonly backendProfileId: string },
	getAgent: () => Agent | undefined,
	isCurrent: () => boolean,
): Promise<void> {
	const { agentId, backendProfileId } = source;
	const observed = await observeRuntimeConvergence(
		{ inspect: () => inspectAgentRuntimeProjection(source) },
		agentId,
		{ maxInspections: READ_LIMIT, shouldContinue: isCurrent },
	);
	if (!isCurrent()) return;
	if (!observed) {
		throw new Error("The backend did not say what the agent runs with.");
	}
	recordTerminalObservation(getAgent(), backendProfileId, observed);
}

/** A failed replacement can have left a reservation without changing the
 * selection. Read once, preserving the original error and the source owner. */
export function refreshAfterFailedRehost(agent: Agent): void {
	const backendProfileId = managedBackendProfileId(agent);
	if (!backendProfileId) return;
	const agentId = agent.id;
	const owner = agentRuntimePresentationOwnerKey(agent);
	void inspectAgentRuntimeProjection({ agentId, backendProfileId })
		.then((observed) => {
			const current = useStore.getState().agents.find((one) => one.id === agentId);
			if (current && agentRuntimePresentationOwnerKey(current) === owner) {
				recordTerminalObservation(current, backendProfileId, observed);
			}
		})
		.catch(() => {});
}

export function recordTerminalObservation(
	agent: Agent | undefined,
	backendProfileId: string,
	observed: DureAgentRuntimeProjectionInspectResultV1,
): void {
	// Nothing runs that has settings to show: a pick reads its own source.
	if (observed.state !== "stable") return;
	const binding = agent?.runtimeBinding;
	if (
		!agent ||
		binding?.runtime !== "hmux_managed_v1" ||
		observed.interactionProfile !== "native_cli" ||
		observed.routeAuthority.profileId !== backendProfileId ||
		observed.sessionId !== binding.sessionId ||
		observed.workspaceId !== binding.workspaceId
	) {
		return;
	}
	recordAgentLaunchPresentation(agent.id, {
		ownerKey: agentRuntimePresentationOwnerKey(agent),
		routeAuthority: observed.routeAuthority,
		selectionRevision: observed.selectionRevision,
		launchSelection: observed.launchSelection,
		pendingNativeRehost: observed.pendingNativeRehost,
		resumeFromPreference: binding.stopFence && sameHmuxManagedGeneration(observed.stopFence, binding.stopFence)
			? observed.resumeFromPreference : undefined,
	});
}

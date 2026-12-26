// Designated store-wiring point for the profile router and both agent surfaces.
// Runtime transitions themselves live in one provider-neutral action; this
// hook only projects their committed state into the mounted pane.

import { useCallback } from "react";
import { useAgentLaunchSelectionView } from "@/components/panels/useAgentLaunchSelectionView";
import { useStructuredAgentRuntimeInvalidation } from "@/components/panels/useStructuredAgentRuntimeInvalidation";
import { useConversationContinuation } from "@/components/sessions/useConversationContinuation";
import { useExitedAtSignIn } from "@/components/sessions/useExitedAtSignIn";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { requestAgentCredentialTransition } from "@/lib/agents/agentCredentialTransition";
import { withLaunchPicksHeld } from "@/lib/agents/agentLaunchHolds";
import {
	type AgentRuntimeTransitionObserver,
	type AgentRuntimeTransitionRequest,
	recoverStructuredAgentRuntimeProjection,
	transitionAgentRuntime,
} from "@/lib/agents/agentRuntimeTransitionAction";
import type { DureAgentRuntimeSourceStopPolicyV1 } from "@/lib/ipc/dureAgentRuntime";
import { useStore } from "@/store";
import type { Agent, Provider } from "@/types";

type PanelRuntimeTransitionRequest = Omit<
	AgentRuntimeTransitionRequest,
	"agentId"
> & {
	requestedAgentId: string;
};

export function useAgentPanelState(agentId: string, panelId: string) {
	const agent = useStore((state) =>
		state.agents.find((candidate) => candidate.id === agentId),
	);
	const { launchSelection, setLaunchState } = useAgentLaunchSelectionView(
		agent,
		agentId,
		{ paneId: panelId },
	);
	const transitionRuntime = useCallback(
		async (
			{ requestedAgentId, ...request }: PanelRuntimeTransitionRequest,
			observer?: AgentRuntimeTransitionObserver,
		) => {
			if (requestedAgentId !== agentId) {
				throw new Error("client_agent_runtime_transition_conflict");
			}
			const current = getAgentById(agentId);
			const run = () =>
				transitionAgentRuntime({ ...request, agentId }, observer);
			return await (current
				? withLaunchPicksHeld(agentBackendProfileId(current), agentId, run)
				: run());
		},
		[agentId],
	);
	const onStructuredRuntimeInvalidated = useStructuredAgentRuntimeInvalidation({
		agentId,
		setLaunchState,
		getAgent: getAgentById,
		recover: recoverStructuredAgentRuntimeProjection,
	});
	const switchAgentToStructuredChat = useCallback(
		async (
			requestedAgentId: string,
			targetCredentialId: string | null,
			sourceStopPolicy: DureAgentRuntimeSourceStopPolicyV1 = "preserve",
			expectedSourceRevision?: number,
		) => {
			if (requestedAgentId !== agentId) {
				throw new Error("client_agent_runtime_transition_conflict");
			}
			await transitionRuntime({
				requestedAgentId,
				targetInteractionProfile: "structured_protocol",
				sourceStopPolicy,
				expectedSourceRevision,
				credentialAction: { targetCredentialId },
			});
		},
		[agentId, panelId, transitionRuntime],
	);
	const switchStructuredAgentToNativeTerminal = useCallback(
		async (
			requestedAgentId: string,
			sourceStopPolicy: DureAgentRuntimeSourceStopPolicyV1 = "preserve",
			expectedSourceRevision?: number,
		) => {
			await transitionRuntime({
				requestedAgentId,
				targetInteractionProfile: "native_cli",
				sourceStopPolicy,
				expectedSourceRevision,
			});
		},
		[transitionRuntime],
	);
	const switchAgentCredential = useCallback(
		async (
			requestedAgentId: string,
			targetCredentialId: string | null,
			sourcePanelId: string,
			options?: {
				shareConversations?: true;
				targetProviderId?: Provider;
				keepCurrentLogin?: true;
			},
		) => {
			if (requestedAgentId !== agentId) {
				throw new Error("client_agent_runtime_transition_conflict");
			}
			return await requestAgentCredentialTransition({
				agentId,
				targetCredentialId,
				sourcePanelId,
				...options,
			});
		},
		[agentId],
	);
	return {
		agent,
		backendManaged: agent?.runtimeBinding?.runtime === "hmux_managed_v1",
		launchSelection,
		onStructuredRuntimeInvalidated,
		switchAgentToStructuredChat,
		switchStructuredAgentToNativeTerminal,
		switchAgentCredential,
	};
}

export function useNativeAgentPanelState(agent: Agent) {
	const agentId = agent.id;
	const agentCwd = useStore((state) => state.sessionCwd[agent.sessionId]);
	const terminalTitle = useStore(
		(state) => state.sessionTitle[agent.sessionId],
	);
	const activity = useStore(
		(state) => state.agentActivity[agentId] ?? "connecting",
	);
	const setAgentActivity = useStore((state) => state.setAgentActivity);
	const accounts = useStore((state) => state.accounts);
	const sshHosts = useStore((state) => state.sshHosts);
	const project = useStore((state) =>
		state.projects.find((candidate) => candidate.id === agent.projectId),
	);
	const exitedAtSignIn = useExitedAtSignIn(agent);
	const continuation = useConversationContinuation(agent);
	return {
		agentCwd,
		terminalTitle,
		activity,
		exitedAtSignIn,
		continuation,
		setAgentActivity,
		accounts,
		sshHosts,
		project,
		getActiveSpaceId,
		getProjectSshHost,
	};
}

/** Store facts the native Agent toolbar reads on every surface (its pane and
 * its large window), so both decide each control from the same state. */
export function useNativeAgentToolbarState(agent: Agent) {
	const accounts = useStore((state) => state.accounts);
	const project = useStore((state) =>
		state.projects.find((candidate) => candidate.id === agent.projectId),
	);
	const agentRuntimeState = useStore(
		(state) => state.sessionAgentRuntimeState[agent.sessionId],
	);
	return { accounts, project, agentRuntimeState, getAgentById };
}

export function useStructuredAgentPanelState(agent: Agent) {
	const agentCwd = useStore((state) => state.sessionCwd[agent.sessionId]);
	const project = useStore((state) =>
		state.projects.find((candidate) => candidate.id === agent.projectId),
	);
	const accounts = useStore((state) => state.accounts);
	const sshHosts = useStore((state) => state.sshHosts);
	const setAgentActivity = useStore((state) => state.setAgentActivity);
	return {
		agentCwd,
		project,
		accounts,
		sshHosts,
		setAgentActivity,
		getActiveSpaceId,
	};
}

function getActiveSpaceId() {
	return useStore.getState().activeSpaceId;
}

function getAgentById(agentId: string) {
	return useStore
		.getState()
		.agents.find((candidate) => candidate.id === agentId);
}

function getProjectSshHost(projectId: string | undefined) {
	const state = useStore.getState();
	const project = state.projects.find(
		(candidate) => candidate.id === projectId,
	);
	return state.sshHosts.find((host) => host.id === project?.sshHostId);
}

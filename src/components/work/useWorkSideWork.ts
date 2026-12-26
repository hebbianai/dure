import { useCallback, useMemo } from "react";
import { useNativeAgentResponseState } from "@/components/agents/useAgentDisplayState";
import { useAgentTitle } from "@/components/agents/useAgentTitle";
import { useAgentRevealTargets } from "@/components/agents/useNextUp";
import { useAgentLaunchPaneId } from "@/components/work/useAgentLaunchPaneId";
import { hostWaitOf } from "@/lib/agents/inputReason";
import { hasSessionAgentRuntimeObservation } from "@/lib/sessions/runtime/sessionRuntimeStoreSlice";
import { agentNow } from "@/lib/work/agentNow";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import { agentRuntimeTransitionBackendProfileId } from "@/lib/agents/agentRuntimeProfileSwitch";
import { transitionAgentRuntime } from "@/lib/agents/agentRuntimeTransitionAction";
import {
	type AgentDisplayState,
	presentedAgentDisplayState,
} from "@/lib/agents/agentStateModel";
import type {
	NativeAgentViewPort,
	NativeAgentViewV1,
} from "@/lib/agents/chatHandover";
import {
	localNativeAgentViewPort,
	setNativeAgentView,
} from "@/lib/agents/chatHandoverRuntime";
import type { DureAgentRuntimeSourceStopPolicyV1 } from "@/lib/ipc/dureAgentRuntime";
import {
	resolveWorkAttentionRoute,
	resolveWorkSideWorkSurface,
	type WorkAttentionRoute,
	workViewAfterSwitchToTerminal,
} from "@/lib/work/workSideWorkView";
import { openAgentSessionWindow } from "@/lib/workspace/window/windows";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** Resolves where clicking an agent's attention mark (approval, input, sign-in)
 * in Work should open so the person can always answer it. */
export function useWorkAttentionRouting(agent: Agent | undefined) {
	const runtime = useStore((store) =>
		agent ? store.sessionAgentRuntimeState[agent.sessionId] : undefined,
	);
	const activity = useStore((store) =>
		agent ? store.agentActivity[agent.id] : undefined,
	);
	const resolved = useAgentAttention((store) =>
		agent ? store.displayStates[agent.id] : undefined,
	);
	const observed = useStore((store) => agent && hasSessionAgentRuntimeObservation(
		store.sessionAgentRuntimeState[agent.sessionId], store.sessionAgentRuntimeObservers[agent.sessionId],
	));
	const wait = observed && runtime?.attention === "input_required" ? hostWaitOf(runtime) : undefined;
	const inTerminal = wait?.reason === "terminal_dialog" || wait?.reason === "first_run_prompt";
	const display = inTerminal ? "input" : presentedAgentDisplayState(resolved, activity);
	const routeFor = useCallback(
		(candidateDisplay: AgentDisplayState): WorkAttentionRoute =>
			resolveWorkAttentionRoute({
				agent,
				runtime,
				display: candidateDisplay,
			}),
		[agent, runtime],
	);
	const currentRoute = useMemo(() => routeFor(display), [routeFor, display]);
	// A Host keeps the attention id through output revisions until this question ends.
	const dialog = inTerminal && agent && runtime?.attentionId && currentRoute.kind === "terminal"
		? JSON.stringify([agent.sessionId, runtime.terminalEpoch, runtime.attentionId])
		: undefined;
	// Also from what was last seen of a session no Host reports on any more.
	const ended = (resolved ?? activity) === "exited";
	return { currentRoute, routeFor, dialog, ended, now: agentNow(display, { runtime, observed }) };
}

/** Store and runtime wiring for the Work side panel's Work tab (#2651):
 * resolves the session surface (Chat, native Conversation, or in-place
 * Terminal), builds the shared chat/terminal view-switch port, and wires Open
 * in a large window. */
export function useWorkSideWork({
	agent,
	nativeView,
	transitioning,
	onSelectNativeView,
}: {
	agent: Agent;
	nativeView: NativeAgentViewV1 | undefined;
	transitioning: boolean;
	onSelectNativeView: (view: NativeAgentViewV1) => void;
}) {
	const { runtime, observed, state } = useNativeAgentResponseState(agent);
	const project = useStore((store) =>
		store.projects.find((candidate) => candidate.id === agent.projectId),
	);
	const agentIds = useMemo(() => [agent.id], [agent.id]);
	const revealTarget = useAgentRevealTargets(agentIds).get(agent.id);
	const title = useAgentTitle(agent);
	const pane = revealTarget?.kind === "pane" ? revealTarget : undefined;
	const launchPaneId = useAgentLaunchPaneId(agent.id, pane?.panelId);
	const paneOwnerId = pane ? `${pane.desktopId}:${pane.panelId}` : undefined;

	const surface = useMemo(
		() =>
			resolveWorkSideWorkSurface({
				agent,
				runtime,
				state,
				observed,
				workView: nativeView,
				transitioning,
			}),
		[agent, runtime, state, observed, nativeView, transitioning],
	);

	const openLargeWindow = useMemo(
		() =>
			surface.canOpenLargeWindow
				? () => void openAgentSessionWindow(agent.id, title, paneOwnerId)
				: undefined,
		[surface.canOpenLargeWindow, agent.id, title, paneOwnerId],
	);

	const showTerminalInPlace = useCallback(() => {
		setNativeAgentView(agent.id, "terminal");
		onSelectNativeView("terminal");
	}, [agent.id, onSelectNativeView]);

	const switchChatToTerminal = useCallback(
		async (
			sourceStopPolicy: DureAgentRuntimeSourceStopPolicyV1,
			expectedSourceRevision?: number,
		) => {
			if (surface.kind !== "chat") return;
			await transitionAgentRuntime({
				agentId: agent.id,
				backendProfileId: surface.target.profile.backendProfileId,
				targetInteractionProfile: "native_cli",
				sourceStopPolicy,
				expectedSourceRevision,
			});
			const nextView = workViewAfterSwitchToTerminal();
			setNativeAgentView(agent.id, nextView);
			onSelectNativeView(nextView);
		},
		[agent.id, surface, onSelectNativeView],
	);

	const nativeViewPort = useMemo<NativeAgentViewPort>(() => {
		const backendProfileId = agentRuntimeTransitionBackendProfileId(
			agent,
			project,
		);
		const base = localNativeAgentViewPort(
			agent.id,
			async (sourceStopPolicy, expectedSourceRevision) => {
				await transitionAgentRuntime({
					agentId: agent.id,
					...(backendProfileId !== undefined ? { backendProfileId } : {}),
					targetInteractionProfile: "structured_protocol",
					sourceStopPolicy,
					expectedSourceRevision,
					credentialAction: {
						targetCredentialId: agentCredentialReferenceId(agent) ?? null,
					},
				});
			},
		);
		return {
			...base,
			setView: async (next) => {
				await base.setView(next);
				onSelectNativeView(next);
			},
		};
	}, [agent, project, onSelectNativeView]);

	return {
		surface,
		runtime,
		displayState: state,
		paneId: pane?.panelId,
		launchPaneId,
		openLargeWindow,
		showTerminalInPlace,
		switchChatToTerminal,
		nativeViewPort,
	};
}

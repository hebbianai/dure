/**
 * Answers a phone that lets an agent go on with another provider (#2857). The
 * decisions are `createHubProviderMoveAnswerer`'s; this supplies the store, the
 * agent's backend and the move itself. Only the main window answers, for the
 * reason `useHubSessionAccount` gives.
 */

import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentManagerBackendProfileId, resolveBackendAgentTarget } from "@/lib/agents/agentBackendProfile";
import { agentCredentialPort } from "@/lib/agents/agentCredentialPort";
import { inspectSelectedAgentRuntimeProjection } from "@/lib/agents/agentRuntimeProjectionRecovery";
import { transitionAgentRuntimeAtRest } from "@/lib/agents/agentRuntimeTransitionAction";
import { presentedAgentDisplayState, resolveAgentState } from "@/lib/agents/agentStateModel";
import { phoneProviderMoveTarget } from "@/lib/agents/providerMove";
import { createHubProviderMoveAnswerer, moveGoesOn } from "@/lib/hub/providerMoveBridge";
import type { HubProviderMoveDispatch } from "@/lib/hub/providerMoveWire";
import { sessionAccountReadPorts } from "@/lib/hub/sessionAccountReadPorts";
import { hubProviderMoveResult } from "@/lib/ipc/system";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { hasSessionAgentRuntimeObservation } from "@/lib/sessions/runtime/sessionRuntimeStoreSlice";
import { reportedError } from "@/lib/work/agentNow";
import { isMainWindow } from "@/lib/workspace/window/windows";
import { useStore } from "@/store";

export function useHubProviderMove(): void {
	useEffect(() => {
		if (!isMainWindow()) return;
		const answer = createHubProviderMoveAnswerer({
			...sessionAccountReadPorts,
			target: (agent) =>
				phoneProviderMoveTarget(agent, agentManagerBackendProfileId(agent), useBackendCompatibilityStore.getState().profiles),
			inspect: async (agent) => {
				const backendProfileId = agentManagerBackendProfileId(agent);
				if (backendProfileId === undefined) return undefined;
				const on = await inspectSelectedAgentRuntimeProjection(agent.id, { backendProfileId });
				return on.state === "stable"
					? { provider: on.providerId, permissionMode: on.launchSelection.permissionMode, atRest: on.atRest }
					: undefined;
			},
			after: (agent) => {
				const state = useStore.getState();
				// The window's display and fallback activity share one slot per
				// ID. Only the session's own Host reading is safe on a collision.
				const byId = resolveBackendAgentTarget(state.agents, state.projects, agent.id);
				const hmux = state.sessionAgentRuntimeState[agent.sessionId];
				const display = byId.kind === "match" && byId.agent === agent
					? presentedAgentDisplayState(useAgentAttention.getState().displayStates[agent.id], state.agentActivity[agent.id])
					: resolveAgentState({
							hmux,
							hmuxObserved: hasSessionAgentRuntimeObservation(hmux, state.sessionAgentRuntimeObservers[agent.sessionId]),
						});
				return moveGoesOn(display, reportedError(agent, state)?.reason);
			},
			move: ({ agentId, backendProfileId }, targetProviderId, accountId) =>
				agentCredentialPort(agentId, backendProfileId).switch(accountId, { targetProviderId, whenIdle: true }),
			cancel: (target, changeId) => transitionAgentRuntimeAtRest({ ...target, edit: { moveTo: "drop" }, expectedChangeId: changeId }),
			report: hubProviderMoveResult,
		});
		let disposed = false;
		const pending = listen<HubProviderMoveDispatch>("hub://provider-move", (event) => {
			void answer(event.payload);
		});
		void pending.then((unlisten) => {
			if (disposed) unlisten();
		});
		return () => {
			disposed = true;
			void pending.then((unlisten) => unlisten());
		};
	}, []);
}

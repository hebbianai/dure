/**
 * Answers a phone that lets an agent go on with another provider (#2857). The
 * decisions are `createHubProviderMoveAnswerer`'s; this supplies the store, the
 * agent's backend and the move itself. Only the main window answers, for the
 * reason `useHubSessionAccount` gives.
 */

import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { agentCredentialPort } from "@/lib/agents/agentCredentialPort";
import { inspectSelectedAgentRuntimeProjection } from "@/lib/agents/agentRuntimeProjectionRecovery";
import { transitionAgentRuntimeAtRest } from "@/lib/agents/agentRuntimeTransitionAction";
import { presentedAgentDisplayState } from "@/lib/agents/agentStateModel";
import { phoneProviderMoveTarget } from "@/lib/agents/providerMove";
import { createHubProviderMoveAnswerer, moveGoesOn } from "@/lib/hub/providerMoveBridge";
import type { HubProviderMoveDispatch } from "@/lib/hub/providerMoveWire";
import { usageRecent } from "@/lib/ipc";
import { createAccountRecoveryClient } from "@/lib/ipc/dureAccountRecovery";
import { readProjectAccounts } from "@/lib/ipc/dureProjectAccounts";
import { hubProviderMoveResult } from "@/lib/ipc/system";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { paneHmuxSessionId } from "@/lib/spaces/hmuxSessionIdentity";
import { refreshWhenBehind } from "@/lib/usage/accountReadingsBehind";
import { createReportedFailures } from "@/lib/work/agentNow";
import { isMainWindow } from "@/lib/workspace/window/windows";
import { useStore } from "@/store";
import type { Agent } from "@/types";

const sessionIdOf = (agent: Agent) => paneHmuxSessionId({ kind: "agent" }, agent);

export function useHubProviderMove(): void {
	useEffect(() => {
		if (!isMainWindow()) return;
		const failures = createReportedFailures();
		const answer = createHubProviderMoveAnswerer({
			agentForSession: (sessionId) => useStore.getState().agents.find((agent) => sessionIdOf(agent) === sessionId),
			agentById: (agentId) => useStore.getState().agents.find((agent) => agent.id === agentId),
			sessionIdOf,
			accounts: () => useStore.getState().accounts,
			projects: () => useStore.getState().projects,
			usage: (provider) => {
				void refreshWhenBehind(provider).catch(() => {});
				return usageRecent(5);
			},
			registry: (backendProfileId, provider, observeLogins) =>
				createAccountRecoveryClient(backendProfileId).get(provider, undefined, { observeLogins }),
			projectAccounts: readProjectAccounts,
			target: (agent) =>
				phoneProviderMoveTarget(agent, agentManagerBackendProfileId(agent), useBackendCompatibilityStore.getState().profiles),
			inspect: async (agent) => {
				const on = await inspectSelectedAgentRuntimeProjection(agent.id, {
					backendProfileId: agentManagerBackendProfileId(agent),
				});
				return on.state === "stable"
					? { provider: on.providerId, permissionMode: on.launchSelection.permissionMode, atRest: on.atRest }
					: undefined;
			},
			after: (agent) => {
				const state = useStore.getState();
				return moveGoesOn(
					presentedAgentDisplayState(useAgentAttention.getState().displayStates[agent.id], state.agentActivity[agent.id]),
					failures([agent], state).get(agent.id)?.reason,
				);
			},
			move: (agentId, targetProviderId, accountId) =>
				agentCredentialPort(agentId).switch(accountId, { targetProviderId, whenIdle: true }),
			cancel: (agentId, changeId) => transitionAgentRuntimeAtRest({ agentId, edit: { moveTo: "drop" }, expectedChangeId: changeId }),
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

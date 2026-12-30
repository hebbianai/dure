/** The account sheet and its other provider read the same window and registry. */
import { findTargetAgent } from "@/lib/agents/agentRuntimeTransitionTarget";
import type { SessionAccountReadPorts } from "@/lib/hub/sessionAccountReads";
import { usageRecent } from "@/lib/ipc";
import { createAccountRecoveryClient } from "@/lib/ipc/dureAccountRecovery";
import { readProjectAccounts } from "@/lib/ipc/dureProjectAccounts";
import { paneHmuxSessionId } from "@/lib/spaces/hmuxSessionIdentity";
import { refreshWhenBehind } from "@/lib/usage/accountReadingsBehind";
import { useStore } from "@/store";
import type { Agent } from "@/types";

const sessionIdOf = (agent: Agent) => paneHmuxSessionId({ kind: "agent" }, agent);

export const sessionAccountReadPorts: SessionAccountReadPorts = {
	agentForSession: (id) => useStore.getState().agents.find((agent) => sessionIdOf(agent) === id),
	agentById: findTargetAgent,
	sessionIdOf,
	accounts: () => useStore.getState().accounts,
	projects: () => useStore.getState().projects,
	// As when the desktop selector opens, late readings are checked again
	// for the next time the phone asks.
	usage: (provider) => {
		void refreshWhenBehind(provider).catch(() => {});
		return usageRecent(5);
	},
	registry: (backendProfileId, provider, observeLogins) =>
		createAccountRecoveryClient(backendProfileId).get(provider, undefined, { observeLogins }),
	projectAccounts: readProjectAccounts,
};

import { createContext, useContext } from "react";
import type { ChatTurnFailureRecovery } from "@/components/agents/chat/ChatTurnFailureActions";
import { useWorkAgentSignIn } from "@/components/work/useWorkAgentSignIn";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { supportsAccounts } from "@/lib/agents/providers";
import type { Agent } from "@/types";

/** Opens where Work changes the account and the model of the agent a
 * conversation is with. */
export const OpenWorkAccount = createContext<(() => void) | undefined>(undefined);

/** What Work can do about `agent`'s failed turn, in the pane's own terms: sign
 * its login in again, choose another account, or say when it goes on by
 * itself. */
export function useWorkTurnRecovery(agent: Agent): ChatTurnFailureRecovery {
	const openAccount = useContext(OpenWorkAccount);
	const signIn = useWorkAgentSignIn(agent);
	const continuesAtMs = useAgentAttention((state) => state.recoveryWaits[agent.id]);
	const switching = useAgentAttention((state) => state.switchingAccount[agent.id]);
	const chooseAccount = supportsAccounts(agent.provider) ? openAccount : undefined;
	return {
		...(signIn && { signIn: { label: signIn.label, codexHome: signIn.codexHome, run: () => void signIn.open() } }),
		...(chooseAccount && { chooseAccount }),
		...(continuesAtMs !== undefined && { continuesAtMs }),
		// Its backend already moves it to another account.
		...(switching && { answered: true }),
	};
}

import { createContext, useContext } from "react";
import type { ChatTurnFailureRecovery } from "@/components/agents/chat/ChatTurnFailureActions";
import { useAgentAccountChoices } from "@/components/agents/useAgentAccountChoices";
import { useUsageLimitEpisode } from "@/components/agents/chat/useUsageLimitDecision";
import { useFailureLimit } from "@/components/agents/chat/useFailureLimit";
import { useNativeAgentToolbarState } from "@/components/panels/useAgentPanelState";
import { useWorkAgentSignIn } from "@/components/work/useWorkAgentSignIn";
import { type LatestTurnFailure, withChosenLogin } from "@/lib/agents/chat/turnFailureCause";
import type { FailureLimit } from "@/lib/agents/chat/turnFailureReason";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { supportsAccounts } from "@/lib/agents/providers";
import type { Agent } from "@/types";

/** Opens where Work changes the account and the model of the agent a
 * conversation is with. */
export const OpenWorkAccount = createContext<(() => void) | undefined>(undefined);

/** What Work can do about `agent`'s turn that failed at `failedAtMs`, in the
 * pane's own terms: sign its login in again, choose another account, or say
 * when it goes on by itself. */
export function useWorkTurnRecovery(agent: Agent, failedAtMs: number | undefined): ChatTurnFailureRecovery {
	const openAccount = useContext(OpenWorkAccount);
	const signIn = useWorkAgentSignIn(agent);
	const continuesAtMs = useAgentAttention((state) => state.recoveryWaits[agent.id]);
	const resumesOn = useAgentAttention((state) => state.recoveryResumesOn[agent.id]);
	const switching = useAgentAttention((state) => state.switchingAccount[agent.id]);
	const answer = useUsageLimitEpisode(agent.id, failedAtMs)?.result;
	const chooseAccount = supportsAccounts(agent.provider) ? openAccount : undefined;
	return {
		...(signIn && { signIn: { label: signIn.label, run: () => void signIn.open() } }),
		...(chooseAccount && { chooseAccount }),
		...(continuesAtMs !== undefined && { continuesAtMs }),
		...(continuesAtMs !== undefined && resumesOn && { continuesOn: { from: agent.provider, to: resumesOn } }),
		// It already moves to another account: by its backend, or by a press here
		// or in its pane.
		...((switching ||
			answer?.kind === "pending" ||
			(answer?.kind === "completed" && answer.continues)) && { answered: true }),
	};
}

/** The limit `agent`'s failed turn reached, for the work beside the
 * conversation, which says it as the conversation's card does. */
export function useWorkFailureLimit(
	agent: Agent,
	failure: LatestTurnFailure | undefined,
	model: string | null,
): FailureLimit | undefined {
	const { accounts, project } = useNativeAgentToolbarState(agent);
	const choices = useAgentAccountChoices(agent, { accounts, project }, false);
	return useFailureLimit({
		agentId: agent.id,
		provider: agent.provider,
		currentCredentialId: choices.current(agentCredentialReferenceId(agent) ?? null)?.id,
		model,
		pool: choices.choices,
		failure: withChosenLogin(failure, agent.provider, choices.choiceOf),
	});
}

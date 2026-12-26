import { agentRecoveryText } from "@/components/agents/AgentRow";
import { useAgentRecovery } from "@/components/agents/useAgentRowFacts";
import { useLoginLabel } from "@/components/agents/useLoginLabel";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { agentAccountLabel } from "@/lib/agents/agentLaunchCredential";
import { pendingAccountSwitch } from "@/lib/agents/agentRuntimeAtRest";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { type RowAccount, rowAccount } from "@/lib/work/rowAccount";

/** What `row` names of its agent's account (`rowAccount`, #3901): nothing,
 * unless the account is what holds the agent. `state` is the display state
 * the row's mark shows, and `signInExit` whether its provider exited at its
 * sign-in screen (`NeedsPerson.signIn`). Only a row that names an account
 * holds the logins' names (`useLoginLabel`): the rule is asked once without
 * them. */
export function useWorkRowAccount(
	row: WorkRow,
	state: AgentDisplayState | undefined,
	signInExit: boolean,
): RowAccount | undefined {
	const agent = row.agent?.app;
	const id = agent?.id ?? "";
	const recovery = useAgentRecovery(id);
	const facts = {
		state,
		signInExit,
		recovery,
		queuedSwitch: agent && pendingAccountSwitch(agent),
		recoveryText: agentRecoveryText,
	};
	const names =
		agent !== undefined &&
		rowAccount({
			...facts,
			current: agentAccountLabel(agent, String),
			label: String,
		}) !== undefined;
	const label = useLoginLabel(names ? agent : undefined);
	if (!agent || !names) return undefined;
	return rowAccount({
		...facts,
		current: agentAccountLabel(agent, label),
		label,
	});
}

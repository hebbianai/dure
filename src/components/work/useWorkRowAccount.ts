import { agentRecoveryText } from "@/components/agents/AgentRow";
import { useAgentRecovery } from "@/components/agents/useAgentRowFacts";
import { useLoginLabel } from "@/components/agents/useLoginLabel";
import { useNeedsPerson } from "@/components/agents/useNeedsPerson";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { pendingAccountSwitch } from "@/lib/agents/agentLaunchCredential";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import {
	agentAccountLabel,
	type RowAccount,
	rowAccount,
} from "@/lib/work/rowAccount";

/** What `row` names of its agent's account (`rowAccount`, #3901): nothing,
 * unless the account is what holds the agent. `state` is the display state
 * the row's mark shows. Only a row that names an account holds the logins'
 * names (`useLoginLabel`): the rule is asked once without them. */
export function useWorkRowAccount(
	row: WorkRow,
	state: AgentDisplayState | undefined,
): RowAccount | undefined {
	const agent = row.agent?.app;
	const id = agent?.id ?? "";
	const recovery = useAgentRecovery(id);
	const signInExit = useNeedsPerson().get(id)?.signIn === true;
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

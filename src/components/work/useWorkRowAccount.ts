import { agentRecoveryText } from "@/components/agents/AgentRow";
import { useLoginLabel } from "@/components/agents/useLoginLabel";
import { useNeedsPerson } from "@/components/agents/useNeedsPerson";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import {
	agentCredentialReferenceId,
	pendingAccountSwitch,
} from "@/lib/agents/agentLaunchCredential";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { t } from "@/lib/i18n";
import { rowAccountNeed } from "@/lib/work/rowAccount";

/** The account a Work list row names, and why it does. */
export interface WorkRowAccount {
	/** The account's label; "→ Work" for the account a queued switch moves
	 * the agent to, as its account control shows it. */
	readonly text: string;
	/** The whole of it in words: the label and why the row names it. */
	readonly why: string;
}

/** What `row` names of its agent's account (#3901): nothing, unless the
 * person must act on it (`rowAccountNeed`). `state` is the display state
 * the row's mark shows. The label is the one the agent's account control
 * shows (`useLoginLabel`), never the name of the account's folder. */
export function useWorkRowAccount(
	row: WorkRow,
	state: AgentDisplayState | undefined,
): WorkRowAccount | undefined {
	const agent = row.agent?.app;
	const id = agent?.id ?? "";
	const continuesAtMs = useAgentAttention((s) => s.recoveryWaits[id]);
	const limitResetsAtMs = useAgentAttention((s) => s.recoveryLimits[id]);
	const switchingAccount = useAgentAttention((s) => s.switchingAccount[id]);
	const signInExit = useNeedsPerson().get(id)?.signIn === true;
	const need =
		agent &&
		rowAccountNeed({
			state,
			signInExit,
			recovery: { continuesAtMs, limitResetsAtMs, switchingAccount },
			queuedSwitch: pendingAccountSwitch(agent),
		});
	const label = useLoginLabel(need ? agent : undefined);
	if (!agent || !need) return undefined;
	const named = (referenceId: string | null | undefined) =>
		referenceId ? label(referenceId) : t("common.default");
	if (need.target !== undefined) {
		const name = named(need.target);
		return {
			text: t("agents.account.switchTarget", { name }),
			why: t("agents.account.switchAfterTurn", { name }),
		};
	}
	const text = named(agentCredentialReferenceId(agent));
	const reason = need.note
		? agentRecoveryText(need.note)
		: t("agents.status.signedOut");
	return { text, why: reason ? `${text} · ${reason}` : text };
}

import type { ReactNode } from "react";
import type { ChatTurnFailureRecovery } from "@/components/agents/chat/ChatTurnFailureActions";
import { useUsageLimitDecision } from "@/components/agents/chat/useUsageLimitDecision";
import { useWorkAccountSwitch } from "@/components/work/useWorkAccountSwitch";
import { accountChoiceLabel } from "@/lib/agents/agentAccountChoices";
import type { LatestTurnFailure } from "@/lib/agents/chat/turnFailureCause";
import { credentialSwitchFailureDescription } from "@/lib/agents/credentialSwitchFailureDescription";
import type { Agent } from "@/types";

/** Moves `agent` to another account of its computer in one press, from the
 * card of the turn that failed on its own (#4493): the account its pane would
 * name, through the switch About runs. */
export function useWorkFailedTurnSwitch(
	agent: Agent,
	failure: LatestTurnFailure | undefined,
): {
	readonly recovery: Pick<ChatTurnFailureRecovery, "switchAccount" | "answered">;
	/** Why the last press didn't move it. */
	readonly failed?: string;
	/** What the switch asks before it goes on. */
	readonly confirmation?: ReactNode;
	readonly dialog: ReactNode;
} {
	const { switcher, transitioning, confirmation, dialog } = useWorkAccountSwitch(
		agent,
		failure?.createdAtMs,
	);
	const accounts = switcher?.accounts ?? [];
	const { decision, episode } = useUsageLimitDecision({
		agentId: agent.id,
		provider: agent.provider,
		currentCredentialId: switcher?.currentAccount?.id,
		pool: accounts,
		failure,
	});
	const answer = episode?.result;
	const failed =
		switcher?.failure ?? (answer?.kind === "failed" ? answer.error : undefined);
	const target =
		decision?.kind === "handoff"
			? accounts.find(({ id }) => id === decision.targetCredentialId)
			: undefined;
	// A press that didn't move it leaves the choice to the account menu, which
	// also signs an account in.
	const offered = switcher && !switcher.disabled && !switcher.pending && !failed && !confirmation;
	return {
		recovery: {
			...(offered && target && {
				switchAccount: {
					targetName: accountChoiceLabel(target),
					run: () => switcher.onSwitch(target.id),
				},
			}),
			...((transitioning ||
				answer?.kind === "pending" ||
				(answer?.kind === "completed" && answer.continues)) && { answered: true }),
		},
		...(failed && !confirmation && { failed: credentialSwitchFailureDescription(failed) }),
		confirmation,
		dialog,
	};
}

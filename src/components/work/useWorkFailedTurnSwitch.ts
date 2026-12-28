import type { ReactNode } from "react";
import type { ChatTurnFailureRecovery } from "@/components/agents/chat/ChatTurnFailureActions";
import { useFailureLimit } from "@/components/agents/chat/useFailureLimit";
import { recoveryAnswers, useUsageLimitDecision } from "@/components/agents/chat/useUsageLimitDecision";
import { useWorkAccountSwitch } from "@/components/work/useWorkAccountSwitch";
import { accountChoiceLabel } from "@/lib/agents/agentAccountChoices";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import type { RecoveryObservation } from "@/lib/agents/accountRecoveryContract";
import { type LatestTurnFailure, withChosenLogin } from "@/lib/agents/chat/turnFailureCause";
import { credentialSwitchFailureDescription } from "@/lib/agents/credentialSwitchFailureDescription";
import { credentialSwitcherLabel } from "@/lib/agents/credentialSwitcherLabel";
import type { Agent } from "@/types";

/** Moves `agent` to another account of its computer in one press, from the
 * card of the turn that failed on its own (#4493): the account its pane would
 * name, through the switch About runs. */
export function useWorkFailedTurnSwitch(
	agent: Agent,
	failure: LatestTurnFailure | undefined,
	/** What the backend's own recovery does about the failure. */
	observed: RecoveryObservation | null | undefined,
	/** The model the agent runs, none while it isn't known. */
	model: string | null,
	/** When the backend says a terminal agent's limit resets (#4592). */
	terminalResetAtMs?: number,
): {
	readonly recovery: Pick<ChatTurnFailureRecovery, "switchAccount" | "answered" | "limit">;
	/** Why the last press didn't move it, or that its switch waits. */
	readonly note?: string;
	/** What the switch asks before it goes on. */
	readonly confirmation?: ReactNode;
	readonly dialog: ReactNode;
} {
	const { switcher, recoveryGroupAllows, transitioning, confirmation, dialog, choiceOf } =
		useWorkAccountSwitch(agent, failure?.createdAtMs);
	const accounts = switcher?.accounts ?? [];
	const currentId = switcher?.currentAccount?.id;
	const failedTurn = withChosenLogin(failure, agent.provider, choiceOf);
	const automaticPool = accounts.filter(
		(account) =>
			account.id === currentId || recoveryGroupAllows(currentId, account.id),
	);
	const limit = useFailureLimit({
		agentId: agent.id,
		provider: agent.provider,
		currentCredentialId: currentId,
		model,
		pool: accounts,
		failure: failedTurn,
		terminalResetAtMs,
	});
	const { decision, episode } = useUsageLimitDecision({
		agentId: agent.id,
		backendProfileId: agentManagerBackendProfileId(agent),
		provider: agent.provider,
		currentCredentialId: currentId,
		model: model ?? limit?.model,
		pool: automaticPool,
		failure: failedTurn,
	});
	const answer = episode?.result;
	// A switch from any other place that answered the failure since outdates
	// what this card's own press said.
	const failed = answer
		? answer.kind === "failed"
			? answer.error
			: undefined
		: switcher?.failure;
	const pending = switcher?.pending;
	const waiting =
		pending &&
		credentialSwitcherLabel({
			switching: false,
			pending,
			accounts: accounts.map((account) => ({ id: account.id, name: accountChoiceLabel(account) })),
			restingDescription: "",
		}).description;
	const note = failed ? credentialSwitchFailureDescription(failed) : waiting;
	const target =
		decision?.kind === "handoff"
			? accounts.find(({ id }) => id === decision.targetCredentialId)
			: undefined;
	// A press that failed for a passing reason can be made again, beside the
	// account menu. After any other, the menu alone, which also signs an
	// account in.
	const again = answer?.kind === "failed" && answer.passes === true;
	const offered = switcher && !switcher.disabled && !pending && (!failed || again) && !confirmation && !recoveryAnswers(observed);
	return {
		recovery: {
			...(offered && target && {
				switchAccount: {
					targetName: accountChoiceLabel(target),
					run: () => switcher.onSwitch(target.id),
					...(again && { again }),
				},
			}),
			...(transitioning && { answered: true }),
			...(limit && { limit }),
		},
		...(note && !confirmation && !transitioning && { note }),
		confirmation,
		dialog,
	};
}

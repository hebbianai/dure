import type { ReactNode } from "react";
import type { ChatTurnFailureRecovery } from "@/components/agents/chat/ChatTurnFailureActions";
import { useFailureLimit } from "@/components/agents/chat/useFailureLimit";
import { recoveryAnswers, useUsageLimitDecision } from "@/components/agents/chat/useUsageLimitDecision";
import { useProviderMoveLogins, useProviderMovePress } from "@/components/agents/chat/useProviderMove";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { useNativeAgentToolbarState } from "@/components/panels/useAgentPanelState";
import { useWorkAccountSwitch } from "@/components/work/useWorkAccountSwitch";
import { accountChoiceLabel } from "@/lib/agents/agentAccountChoices";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import type { RecoveryObservation } from "@/lib/agents/accountRecoveryContract";
import { type LatestTurnFailure, withChosenLogin } from "@/lib/agents/chat/turnFailureCause";
import { credentialSwitchFailureDescription } from "@/lib/agents/credentialSwitchFailureDescription";
import { credentialSwitcherLabel } from "@/lib/agents/credentialSwitcherLabel";
import { providerMoveFailureReason, providerMoveTarget } from "@/lib/agents/providerMove";
import { t } from "@/lib/i18n";
import type { DureProviderPermissionModeV1 } from "@/lib/ipc/dureAgentRuntimeTypes";
import { type Agent, PROVIDERS } from "@/types";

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
	/** Its permission mode, none while it isn't read: whether another provider
	 * can go on with it (#2857). */
	permissionMode?: DureProviderPermissionModeV1,
): {
	readonly recovery: Pick<ChatTurnFailureRecovery, "switchAccount" | "answered" | "limit" | "goOnWith" | "moveFailure">;
	/** Why the last press didn't move it, or that its switch waits. */
	readonly note?: string;
	/** What the switch asks before it goes on. */
	readonly confirmation?: ReactNode;
	readonly dialog: ReactNode;
} {
	const { switcher, recoveryGroupAllows, own, moves, transitioning, confirmation, dialog, choiceOf } =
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
	const { accounts: registered, project } = useNativeAgentToolbarState(agent);
	const other = useProviderMoveLogins(agent, {
		accounts: registered,
		project,
		own,
		currentCredentialId: currentId,
		permissionMode,
	});
	const to = other.provider;
	const moveTo = to &&
		other.pool.length > 0 && {
			provider: to,
			pool: other.pool,
			perform: (credentialId: string) => moves.switch(credentialId, { targetProviderId: to }),
			skip: other.skip,
		};
	const { credentialFailure, decision, episode, move, clear } = useUsageLimitDecision({
		agentId: agent.id,
		backendProfileId: agentManagerBackendProfileId(agent),
		provider: agent.provider,
		currentCredentialId: currentId,
		model: model ?? limit?.model,
		pool: automaticPool,
		failure: failedTurn,
		moveTo: moveTo || undefined,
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
	const locked = !switcher || !!switcher.disabled || !!pending || !!confirmation || transitioning;
	const press = useProviderMovePress({
		agentId: agent.id,
		failure: credentialFailure,
		move,
		moveTo: moveTo || undefined,
		locked,
		handled: answer !== undefined && answer.kind !== "failed",
		clear,
	});
	// Dure moves it by itself once its terminal holds no unsent text (#2857):
	// a press would be refused for the same text.
	const heldForText = useAgentAttention((state) => state.movesHeldForText[agent.id] === true);
	const takesOver = heldForText ? providerMoveTarget(agent.provider, permissionMode ?? "default", true) : undefined;
	const goOnWith =
		takesOver ? undefined : press.moving ??
		(locked || (answer && answer.kind !== "failed") || recoveryAnswers(observed) ? undefined : press.offer);
	const note = takesOver
		? t("agents.chat.recovery.goOnWithAfterInput", { provider: PROVIDERS[takesOver].label })
		: press.failed ? undefined : failed ? credentialSwitchFailureDescription(failed) : waiting;
	const target =
		decision?.kind === "handoff"
			? accounts.find(({ id }) => id === decision.targetCredentialId)
			: undefined;
	// A press that failed for a passing reason stays offered beside the
	// account menu. After any other failure, the menu alone stays, which also
	// signs an account in.
	const again = answer?.kind === "failed" && answer.passes === true;
	const offered = switcher && !switcher.disabled && !pending && (!failed || again) && !confirmation && !recoveryAnswers(observed);
	return {
		recovery: {
			...(offered && target && {
				switchAccount: {
					targetName: accountChoiceLabel(target),
					run: () => switcher.onSwitch(target.id),
				},
			}),
			...(transitioning && { answered: true }),
			...(goOnWith && {
				goOnWith: {
					provider: goOnWith.provider,
					...(goOnWith.named && { account: goOnWith.targetName }),
					moving: goOnWith.moving === true,
					run: () => void press.request().catch(() => {}),
				},
			}),
			// Its own button says that it moves.
			...(press.moving && { answered: false }),
			...(press.failed && !takesOver && {
				moveFailure: {
					provider: press.failed.provider,
					reason: providerMoveFailureReason(press.failed.error),
					failed: press.failed.failed,
				},
			}),
			...(limit && { limit }),
		},
		...(note && !confirmation && !transitioning && { note }),
		confirmation,
		dialog,
	};
}

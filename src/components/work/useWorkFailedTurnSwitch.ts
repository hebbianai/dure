import { createElement, type ReactNode, useState } from "react";
import type { ChatTurnFailureRecovery } from "@/components/agents/chat/ChatTurnFailureActions";
import { useFailureLimit } from "@/components/agents/chat/useFailureLimit";
import { recoveryAnswers, useUsageLimitDecision } from "@/components/agents/chat/useUsageLimitDecision";
import { useProviderMoveLogins, useProviderMovePress } from "@/components/agents/chat/useProviderMove";
import { useServerName } from "@/components/agents/useFolderQuestionNames";
import { KeepWhole } from "@/components/common/KeepWhole";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { useNativeAgentToolbarState } from "@/components/panels/useAgentPanelState";
import { useWorkAccountSwitch } from "@/components/work/useWorkAccountSwitch";
import { accountChoiceLabel } from "@/lib/agents/agentAccountChoices";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { agentRuntimeTransitionBackendProfileId } from "@/lib/agents/agentRuntimeProfileSwitch";
import type { RecoveryObservation } from "@/lib/agents/accountRecoveryContract";
import { type LatestTurnFailure, withChosenLogin } from "@/lib/agents/chat/turnFailureCause";
import { credentialSwitchFailureDescription } from "@/lib/agents/credentialSwitchFailureDescription";
import { credentialSwitcherLabel } from "@/lib/agents/credentialSwitcherLabel";
import { providerMoveFailureReason, providerMoveTarget } from "@/lib/agents/providerMove";
import { t } from "@/lib/i18n";
import type { DureProviderPermissionModeV1 } from "@/lib/ipc/dureAgentRuntimeTypes";
import {
	keptForProjects,
	isProjectAccountsNotAllowed,
	projectAccountsGoesByOtherApp,
	runWithManualMoveOverride,
} from "@/lib/ipc/dureProjectAccounts";
import { isMainWindow } from "@/lib/workspace/window/windows";
import { type Agent, PROVIDERS, type Provider } from "@/types";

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
	const [outsideMoveConfirm, setOutsideMoveConfirm] = useState<{
		keptFor?: string;
		readonly provider: Provider;
		readonly accountId: string;
		readonly accountName: string;
		readonly busy?: boolean;
		readonly otherApp?: boolean;
	}>();
	const [outsideMoveError, setOutsideMoveError] = useState<string>();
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
	const locked =
		!switcher ||
		!!switcher.disabled ||
		!!pending ||
		!!confirmation ||
		!!outsideMoveConfirm ||
		transitioning;
	const press = useProviderMovePress({
		agentId: agent.id,
		failure: credentialFailure,
		move,
		moveTo: moveTo || undefined,
		locked,
		handled: answer !== undefined && answer.kind !== "failed",
		clear,
	});
	const confirmOutsideProviderMove = async (replace = false) => {
		if (!outsideMoveConfirm) return;
		const pendingMove = outsideMoveConfirm;
		setOutsideMoveConfirm({ ...pendingMove, busy: true });
		setOutsideMoveError(undefined);
		try {
			const profileId =
				agentRuntimeTransitionBackendProfileId(agent, project) ?? "local";
			await runWithManualMoveOverride(
				profileId,
				agent.id,
				{
					kind: "account",
					providerId: pendingMove.provider,
					accountId: pendingMove.accountId,
				},
				(override) =>
					moves.switch(pendingMove.accountId, {
						targetProviderId: pendingMove.provider,
						projectAccountsOverride: override,
					}),
				{ replace },
			);
			clear();
			setOutsideMoveConfirm(undefined);
		} catch (error) {
			if (projectAccountsGoesByOtherApp(error)) {
				setOutsideMoveConfirm({ ...pendingMove, otherApp: true });
				return;
			}
			setOutsideMoveConfirm(undefined);
			setOutsideMoveError(
				error instanceof Error ? error.message : String(error),
			);
		}
	};
	// Dure moves it by itself once its terminal holds no unsent text (#2857):
	// a press would be refused for the same text.
	const heldForText = useAgentAttention((state) => state.movesHeldForText[agent.id] === true);
	const takesOver = heldForText ? providerMoveTarget(agent.provider, permissionMode ?? "default", true) : undefined;
	const goOnWith =
		takesOver ? undefined : press.moving ??
		(locked || (answer && answer.kind !== "failed") || recoveryAnswers(observed) ? undefined : press.offer);
	const note = takesOver
		? t("agents.chat.recovery.goOnWithAfterInput", { provider: PROVIDERS[takesOver].label })
		: outsideMoveError
			? outsideMoveError
			: press.failed
				? undefined
				: failed
					? credentialSwitchFailureDescription(failed)
					: waiting;
	const target =
		decision?.kind === "handoff"
			? accounts.find(({ id }) => id === decision.targetCredentialId)
			: undefined;
	// A press that failed for a passing reason stays offered beside the
	// account menu. After any other failure, the menu alone stays, which also
	// signs an account in.
	const again = answer?.kind === "failed" && answer.passes === true;
	const offered =
		switcher &&
		!switcher.disabled &&
		!pending &&
		(!failed || again) &&
		!confirmation &&
		!outsideMoveConfirm &&
		!recoveryAnswers(observed);
	const moveProfileId = agentRuntimeTransitionBackendProfileId(agent, project);
	const otherAppServer =
		useServerName(
			moveProfileId && moveProfileId !== "local" ? moveProfileId : undefined,
		) ??
		moveProfileId ??
		"";
	const otherAppQuestion = t("settings.projectAccounts.otherApp", {
		server: otherAppServer,
	});
	const outsideMoveConfirmationNode = outsideMoveConfirm
		? createElement(
				InlineConfirmRow,
				{
					wholeQuestion: true,
					confirmVariant: "default",
					busy: outsideMoveConfirm.busy,
					question: outsideMoveConfirm.otherApp
						? otherAppQuestion
						: t(outsideMoveConfirm.keptFor ? "settings.accountKeep.move" : "agents.projectAccounts.switchConfirm", {
								projects: outsideMoveConfirm.keptFor ?? "",
								account: outsideMoveConfirm.accountName,
								project: project?.name ?? agent.projectId,
								agent: agentDisplayName(agent),
							}),
					confirmLabel: outsideMoveConfirm.otherApp
						? t("agents.projectAccounts.replaceAndGoOn")
						: t("agents.projectAccounts.goOnWithButton", {
								provider: PROVIDERS[outsideMoveConfirm.provider].label,
								account: outsideMoveConfirm.accountName,
							}),
					onCancel: () => setOutsideMoveConfirm(undefined),
					onConfirm: () =>
						void confirmOutsideProviderMove(outsideMoveConfirm.otherApp === true),
				},
				outsideMoveConfirm.otherApp
					? createElement(KeepWhole, {
							text: otherAppQuestion,
							name: otherAppServer,
						})
					: undefined,
			)
		: undefined;
	const activeConfirmation = outsideMoveConfirmationNode ?? confirmation;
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
					run: () =>
						void press.request().catch((error: unknown) => {
							if (!isProjectAccountsNotAllowed(error)) return;
							if (!isMainWindow()) {
								setOutsideMoveError(t("agents.projectAccounts.mainWindowOnly"));
								return;
							}
							const targetChoice = other.choiceOf(goOnWith.targetCredentialId);
							setOutsideMoveConfirm({
								keptFor: keptForProjects(error),
								provider: goOnWith.provider,
								accountId: goOnWith.targetCredentialId,
								accountName: targetChoice
									? accountChoiceLabel(targetChoice)
									: goOnWith.targetCredentialId,
							});
						}),
				},
			}),
			// Its own button says that it moves.
			...(press.moving && { answered: false }),
			...(press.failed && !takesOver && !outsideMoveConfirm && !outsideMoveError && {
				moveFailure: {
					provider: press.failed.provider,
					reason: providerMoveFailureReason(press.failed.error),
					failed: press.failed.failed,
				},
			}),
			...(limit && { limit }),
		},
		...(note && !activeConfirmation && !transitioning && { note }),
		confirmation: activeConfirmation,
		dialog,
	};
}

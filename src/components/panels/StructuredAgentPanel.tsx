import { useSurfaceCommit } from "@/components/common/usePageWork";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { useCallback, useEffect } from "react";
import {
	type AgentConversationHistoryActionLease,
	AgentConversationHistoryControl,
} from "@/components/agents/AgentConversationHistoryControl";
import { AgentStatusCard } from "@/components/agents/AgentStatusCard";
import { ChatStatusCardMessage } from "@/components/agents/chat/ChatStatusCardMessage";
import { useAgentChatSession } from "@/components/agents/chat/useAgentChatSession";
import { useApprovedPlanPermissionSelection } from "@/components/agents/chat/useApprovedPlanPermissionSelection";
import { useChatLaunchSelectionOwner } from "@/components/agents/chat/useChatLaunchSelectionOwner";
import { useChatPaneActions } from "@/components/agents/chat/useChatPaneActions";
import { useConversationTitle } from "@/components/agents/chat/useConversationTitle";
import { useFailureLimit } from "@/components/agents/chat/useFailureLimit";
import { useGoOn } from "@/components/agents/chat/useGoOn";
import { useProviderMoveLogins } from "@/components/agents/chat/useProviderMove";
import { useGoOnWithModel } from "@/components/agents/chat/useGoOnWithModel";
import { useUsageLimitHandoff } from "@/components/agents/chat/useUsageLimitHandoff";
import { useAgentRecoveryRead } from "@/components/agents/chat/useAgentRecoveryRead";
import {
	refreshAgentRuntimeRepairOf,
	useAgentRuntimeRepair,
} from "@/components/agents/chat/useAgentRuntimeRepair";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { openAgentRemovalDialog } from "@/lib/agents/agentRemovalDialog";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { openConversationAgent } from "@/lib/sessions/managed/unlistedConversationHolder";
import { presentedModel } from "@/lib/agents/agentLaunchSelectionSurface";
import {
	isSwitchReplaceable,
	isSwitchUnderWay,
	occupiedFolderAlternative,
} from "@/lib/agents/accountSwitchFailure";
import { agentRuntimeTransitionBackendProfileId } from "@/lib/agents/agentRuntimeProfileSwitch";
import { structuredAgentPaneMoves } from "@/lib/agents/chat/structuredAgentPaneSurface";
import { useAgentPaneAttentionAck } from "@/components/agents/useAgentPaneAttentionAck";
import { useAgentAccountChoices } from "@/components/agents/useAgentAccountChoices";
import { useAgentAccountName } from "@/components/agents/useAgentRowFacts";
import { useAgentConversations } from "@/components/agents/useAgentConversations";
import { useRuntimeOwnedValue } from "@/components/agents/useRuntimeOwnedValue";
import { presentForkInAgentPanelDesktop } from "@/components/panels/AgentPanelToolbarFrame";
import type { AgentPanelDockProps } from "@/components/panels/agentPanelContract";
import {
	useStructuredAgentPanelState,
} from "@/components/panels/useAgentPanelState";
import {
	AgentLargeViewSourceProxy,
	useAgentLargeViewSource,
} from "@/components/workspace/AgentLargeViewSourceProxy";
import { useAgentSessionPanePublication } from "@/components/workspace/useAgentSessionPaneChannel";
import { useAgentSessionLaunchSelectionPublication } from "@/components/workspace/useAgentSessionWindowLaunchSelection";
import { StructuredAgentView } from "@/components/panels/StructuredAgentView";
import {
	boundedPaneText,
	recoveryReadRevision,
	structuredAgentRecoveryHold,
} from "@/components/panels/structuredAgentRecoveryHeld";
import {
	type StructuredAgentPaneSurface,
	StructuredAgentPaneRefusal,
} from "@/lib/agents/chat/structuredAgentPaneSurface";
import {
	backendKeepsCurrentLogin,
	keptLoginOf,
} from "@/lib/agents/keepCurrentLogin";
import { agentRuntimeTransitionRefusal } from "@/lib/ipc/dureAgentRuntime";
import { publishAgentSessionChatPane } from "@/lib/workspace/window/agentSessionWindowChatPane";
import { bringWindowForward } from "@/lib/workspace/window/bringWindowForward";
import { useNamedPaneAction } from "@/components/workspace/useNamedPaneAction";
import { AgentPluginClaimStatus } from "@/components/plugins/AgentPluginClaimStatus";
import { useWorkspaceRuntimeDesktopId } from "@/components/workspace/WorkspaceRuntimeContext";
import { useBackendStarting } from "@/lib/platform/previousBackend";
import { managedLiveConversationHistoryAvailable } from "@/lib/agents/agentConversationHistory";
import type { AgentCredentialTransitionResult } from "@/lib/agents/agentCredentialTransition";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import { agentProviderCatalogSource } from "@/lib/agents/providerModelCatalogSource";
import { localAgentProjectMovePort } from "@/lib/agents/agentProjectMovePort";
import type { AgentRuntimeLaunchSelectionView } from "@/lib/agents/agentRuntimeLaunchSelection";
import {
	agentRuntimePaneActionOwnerKey,
	runAgentRuntimePaneAction,
} from "@/lib/agents/agentRuntimePaneAction";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import type { StructuredAgentRuntimeProjectionGenerationV1 } from "@/lib/agents/agentRuntimeProjectionRecovery";
import type { AgentStructuredInteractionProfileV1 } from "@/lib/agents/chat/agentInteractionProfile";
import { agentSignIn } from "@/lib/agents/chat/agentSignIn";
import { latestTurnFailure, withChosenLogin } from "@/lib/agents/chat/turnFailureCause";
import { providerMoveFailureReason } from "@/lib/agents/providerMove";
import { noteProviderSignedIn } from "@/lib/agents/providerSignIn";
import { usageLimitHandoffState } from "@/lib/agents/usageLimitHandoffState";
import {
	supportsAccounts,
	supportsStructuredChat,
} from "@/lib/agents/providers";
import type { DureAgentRuntimeSourceStopPolicyV1 } from "@/lib/ipc/dureAgentRuntime";
import {
	isProjectAccountsNotAllowed,
	type ProjectAccountsManualMoveOverrideV1,
} from "@/lib/ipc/dureProjectAccounts";
import {
	launchManagedConversationTargetInSibling,
	managedConversationLaunchFailureMessage,
} from "@/lib/sessions/managed/managedConversationLaunch";
import { openCommandTerminalOn } from "@/lib/workspace/dock/openCommandTerminal";
import { openTerminal } from "@/lib/workspace/dock/terminalOpen";
import { resolveAgentPaneTitle } from "@/lib/workspace/pane/paneTitle";
import { applyAutomaticPaneTitle } from "@/lib/workspace/pane/paneTitleOverrideStore";
import { workspacePerformance } from "@/lib/workspace/performance/workspacePerformance";
import type { Agent, Provider } from "@/types";

export function StructuredAgentPanel({
	agent,
	historyActionLease,
	profile,
	panelProps,
	launchSelection,
	statusCard = false,
	onRuntimeInvalidated,
	switchCredential,
	switchToNativeTerminal,
}: {
	agent: Agent;
	historyActionLease: AgentConversationHistoryActionLease;
	profile: AgentStructuredInteractionProfileV1;
	panelProps: AgentPanelDockProps;
	launchSelection: AgentRuntimeLaunchSelectionView;
	/** The pane is too small to read: its status card replaces the chat view.
	 * The conversation session above stays owned by this pane. */
	statusCard?: boolean;
	onRuntimeInvalidated(
		generation: StructuredAgentRuntimeProjectionGenerationV1,
	): boolean | Promise<boolean>;
	switchCredential: (
		agentId: string,
		targetCredentialId: string | null,
		options?: {
			targetProviderId?: Provider;
			keepCurrentLogin?: true;
			projectAccountsOverride?: ProjectAccountsManualMoveOverrideV1;
		},
	) => Promise<AgentCredentialTransitionResult>;
	switchToNativeTerminal: (
		agentId: string,
		sourceStopPolicy?: DureAgentRuntimeSourceStopPolicyV1,
		expectedSourceRevision?: number,
	) => Promise<void>;
}) {
	useSurfaceCommit("commit.chatPane");
	const runtimeOwnerKey = agentRuntimePresentationOwnerKey(agent);
	const {
		agentCwd,
		project,
		accounts,
		sshHosts,
		setAgentActivity,
		getActiveSpaceId,
	} = useStructuredAgentPanelState(agent);
	// A runtime the conversation lost may have been stopped for a change that
	// did not start; the pane's snapshot of it cannot tell, so read it again.
	const onSessionRuntimeInvalidated = useCallback(
		(generation: StructuredAgentRuntimeProjectionGenerationV1) => {
			refreshAgentRuntimeRepairOf(agent.id);
			return onRuntimeInvalidated(generation);
		},
		[agent.id, onRuntimeInvalidated],
	);
	const session = useAgentChatSession(
		agent.id,
		profile,
		onSessionRuntimeInvalidated,
	);
	// The pane owns the launch selection, so it follows an approved plan here
	// even while the Agent's large window presents the conversation.
	useApprovedPlanPermissionSelection(session, launchSelection);
	const activeTurn = "activeTurn" in session ? session.activeTurn : undefined;
	const answeringRequestId =
		"answeringRequestId" in session ? session.answeringRequestId : undefined;
	const conversationTitle = useConversationTitle(agent.id);
	// Structured chat sessions have no hmux terminal, so the semantic-state
	// watch never feeds them; this pane is the one activity producer for its
	// agent, mirroring the turn lifecycle the chat controller already owns.
	const backendStarting = useBackendStarting(profile.backendProfileId);
	const chatActivity =
		activeTurn || session.sending
			? ("working" as const)
			: session.phase === "connecting" || session.phase === "detached" || (backendStarting && session.phase === "error")
				? ("connecting" as const)
				: ("waiting" as const);
	useEffect(() => {
		setAgentActivity(agent.id, chatActivity);
	}, [agent.id, chatActivity, setAgentActivity]);
	const [accountFailure, setAccountFailure] =
		useRuntimeOwnedValue<string>(runtimeOwnerKey);
	// The account a switch the backend already admitted waits for, while
	// the failure says it is under way (#2662), and whether choosing the
	// account the agent still runs on keeps it (#3836).
	const [waitingAccount, setWaitingAccount] = useRuntimeOwnedValue<{
		accountId: string | null;
		/** Unset after a switch that couldn't end that way, a move to another
		 * provider; false when the backend needs an update for it. */
		keepsCurrent?: boolean;
	}>(runtimeOwnerKey);
	// The account a switch that failed was moving to, which the switcher
	// offers to sign in when that switch found it signed out (#2662), plus
	// any backend-suggested alternative on an occupied-folder refusal (#3530).
	const [failedAccount, setFailedAccount] = useRuntimeOwnedValue<{
		accountId: string | null;
		alternativeId?: string;
	}>(runtimeOwnerKey);
	const [ownedAccountBusy, setAccountBusy] =
		useRuntimeOwnedValue<boolean>(runtimeOwnerKey);
	const [ownedProfileBusy, setProfileBusy] =
		useRuntimeOwnedValue<boolean>(runtimeOwnerKey);
	const [ownedProjectMoveBusy, setProjectMoveBusy] =
		useRuntimeOwnedValue<boolean>(runtimeOwnerKey);
	const [conversationFailure, setConversationFailure] =
		useRuntimeOwnedValue<string>(runtimeOwnerKey);
	const { conversations, load: loadConversations } = useAgentConversations({
		agent,
		accounts,
		project,
		sshHosts,
		onFailure: (error) =>
			setConversationFailure(
				error === undefined
					? undefined
					: error instanceof Error
						? error.message
						: String(error),
			),
	});
	const accountBusy = ownedAccountBusy ?? false;
	const profileBusy = ownedProfileBusy ?? false;
	const projectMoveBusy = ownedProjectMoveBusy ?? false;
	const chatInputLocked = accountBusy || profileBusy || projectMoveBusy;
	const paneId = panelProps.api.id;
	// The pane keeps its launch pills while its large window shows the
	// conversation, or its status card does: the window follows the pills the
	// pane publishes, and its picks run here (#2718). Work's box makes its own
	// from the same launch selection (#4171).
	const catalogSource = agentProviderCatalogSource(agent, project, accounts);
	const launchControls = useChatLaunchSelectionOwner(session, {
		agentId: agent.id,
		launch: launchSelection,
		catalogSource,
		busy: chatInputLocked,
	});
	useAgentSessionLaunchSelectionPublication(
		paneId,
		launchControls.launchSelection,
	);
	const paneDesktopId = useWorkspaceRuntimeDesktopId();
	const largeView = useAgentLargeViewSource(
		{
			agentId: agent.id,
			sourceWindowLabel: getCurrentWebviewWindow().label,
		},
		paneId,
	);
	useAgentPaneAttentionAck(agent.id, panelProps.api);
	// `/clear` in the composer is the history menu's "new conversation": the
	// same sibling-pane launch, under the same pane-owned action lease.
	const newConversationAvailable = managedLiveConversationHistoryAvailable({
		activity: chatActivity,
		binding: undefined,
		interactionProfile: agent.interactionProfile,
		projectKind: project?.kind,
		provider: agent.provider,
	});
	const launchNewConversation = async () => {
		const target = { kind: "fresh" } as const;
		const ran = await historyActionLease
			.run(target, async () => {
				await launchManagedConversationTargetInSibling({
					sourceAgentId: agent.id,
					desktopId: paneDesktopId ?? getActiveSpaceId(),
					referencePanelId: paneId,
					target,
				});
			})
			.catch((error: unknown) => {
				throw new Error(managedConversationLaunchFailureMessage(error));
			});
		if (!ran) throw new StructuredAgentPaneRefusal();
	};
	const turnFailure =
		activeTurn || !("page" in session)
			? undefined
			: latestTurnFailure(session.page?.latestFailure, session.page?.rows);

	useEffect(() => {
		applyAutomaticPaneTitle(
			panelProps.api,
			resolveAgentPaneTitle({
				agent,
				runtimeTitle: conversationTitle,
				opaqueConversationId: agent.conversationId,
				directoryCandidates: [agentCwd, agent.worktreePath],
			}),
		);
	}, [agent, agentCwd, conversationTitle, panelProps.api]);

	useEffect(() => {
		if (!panelProps.api.isVisible) return;
		if (paneDesktopId && getActiveSpaceId() !== paneDesktopId) return;
		// A status card paints no conversation, so its wait is not an open time.
		if (statusCard) return;
		workspacePerformance.beginPaneOpen(paneId, `agent:${agent.provider}`);
		return () => workspacePerformance.cancelPaneOpen(paneId);
	}, [
		agent.provider,
		getActiveSpaceId,
		paneDesktopId,
		paneId,
		panelProps.api,
		statusCard,
	]);

	const markReady = useCallback(
		() => workspacePerformance.markPaneReady(paneId),
		[paneId],
	);
	// The View draws the menu and observes the logins while it is open; the
	// pane's own moves (handoff, pane actions) need only which they are.
	const accountChoices = useAgentAccountChoices(
		agent,
		{ accounts, project },
		false,
	);
	const accountPool = accountChoices.choices;
	const credentialReferenceId = agentCredentialReferenceId(agent);
	const currentAccount = accountChoices.current(credentialReferenceId);
	// Where every account of its own is at the limit, the agent can go on with
	// another provider's login.
	const moveLogins = useProviderMoveLogins(agent, {
		accounts,
		project,
		own: accountChoices,
		currentCredentialId: currentAccount?.id,
		permissionMode: launchSelection.loaded ? launchSelection.permissionMode : undefined,
	});
	const moveTarget = moveLogins.provider;
	const remoteHost =
		project?.kind === "ssh"
			? sshHosts.find((host) => host.id === project.sshHostId)
			: undefined;
	const chatMutationBusy =
		answeringRequestId !== undefined || session.sending || session.interrupting;
	const structuredActionBusy =
		Boolean(activeTurn) || chatMutationBusy || launchSelection.switching;
	// The backend owns whether a live source can be preserved or must be
	// discarded; an active turn must never remove the user's terminal escape.
	const runtimeProfileSwitchBusy =
		chatMutationBusy || launchSelection.switching;
	const runtimeSwitchLocked = chatInputLocked || runtimeProfileSwitchBusy;
	useNamedPaneAction(
		paneId,
		"switch_runtime:terminal",
		supportsStructuredChat(agent.provider) &&
			!runtimeSwitchLocked,
		() =>
			runAgentRuntimePaneAction((sourceStopPolicy, expectedSourceRevision) =>
				switchToNativeTerminal(
					agent.id,
					sourceStopPolicy,
					expectedSourceRevision,
				),
			),
		agentRuntimePaneActionOwnerKey(agent),
	);
	// The one pane-scoped account switch: the toolbar switcher, the recovery
	// banner, the usage-limit handoff, and the pane actions all run this.
	const performAccountSwitch = (
		accountId: string | null,
		targetProviderId?: Provider,
		projectAccountsOverride?: ProjectAccountsManualMoveOverrideV1,
	): Promise<AgentCredentialTransitionResult> => {
		const targetAccount = (
			targetProviderId ? moveLogins : accountChoices
		).choiceOf(accountId);
		if ((accountId || targetProviderId) && !targetAccount) {
			return Promise.reject(new Error("credential_reference_unavailable"));
		}
		// The account the agent runs on, chosen where the menu offered to stay
		// on it, ends the switch that waits: it never switches (#3836).
		const kept = targetProviderId
			? undefined
			: keptLoginOf({
					pickedId: accountId,
					referenceId: credentialReferenceId,
					current: currentAccount,
					waiting: waitingAccount,
					underWay: isSwitchReplaceable(accountFailure),
				});
		setAccountFailure(undefined);
		setFailedAccount(undefined);
		setAccountBusy(true);
		// Where it takes the agent, so that its arrival answers the failure
		// when its own answer can't; keeping this login takes it nowhere.
		const recoveryAttempt = turnFailure
			? usageLimitHandoffState.begin(
					agent.id,
					turnFailure.createdAtMs,
					accountId !== null && kept === undefined
						? {
								provider: targetProviderId ?? agent.provider,
								credentialId: targetAccount?.id ?? accountId,
							}
						: undefined,
				)
			: undefined;
		// Manual toolbar/CLI recovery consumes the same failed attempt.
		return usageLimitHandoffState
			.settleBy(recoveryAttempt, () =>
				targetProviderId
					? switchCredential(agent.id, accountId, {
							targetProviderId,
							...(projectAccountsOverride && { projectAccountsOverride }),
						})
					: kept !== undefined
						? switchCredential(agent.id, kept, { keepCurrentLogin: true })
						: projectAccountsOverride
							? switchCredential(agent.id, accountId, {
									projectAccountsOverride,
								})
							: switchCredential(agent.id, accountId),
			)
			.catch(async (error: unknown) => {
				if (
					isProjectAccountsNotAllowed(error) &&
					projectAccountsOverride === undefined
				) {
					throw error;
				}
				// A switch to another provider can't end by keeping this login.
				const underWay = isSwitchUnderWay(error);
				const keepsCurrent =
					underWay && !targetProviderId
						? await backendKeepsCurrentLogin(
								agentRuntimeTransitionBackendProfileId(agent, project),
							)
						: undefined;
				setWaitingAccount(
					underWay
						? { accountId, ...(keepsCurrent !== undefined && { keepsCurrent }) }
						: undefined,
				);
				const alternativeId = occupiedFolderAlternative(error);
				setFailedAccount(
					underWay || targetProviderId
						? undefined
						: {
								accountId,
								...(alternativeId ? { alternativeId } : {}),
							},
				);
				setAccountFailure(
					error instanceof Error ? error.message : String(error),
				);
				throw error;
			})
			.finally(() => setAccountBusy(false));
	};
	// The toolbar switcher's own disabled predicate; the pane actions and the
	// automatic handoff honour exactly the same lock.
	const accountMovesLocked = chatInputLocked || structuredActionBusy;
	const pageRecovery = "page" in session ? session.page?.recovery : undefined;
	// Why recovery keeps this conversation on its account and every move it
	// made, read again whenever the conversation's recovery moves on.
	const backendProfileId = agentRuntimeTransitionBackendProfileId(agent, project);
	const recoveryRead = useAgentRecoveryRead(
		agent.id,
		backendProfileId,
		recoveryReadRevision(pageRecovery),
	);
	const accountName = useAgentAccountName(agent);
	const { heldDetailText, held } = structuredAgentRecoveryHold({
		held: recoveryRead?.held,
		heldDetail: recoveryRead?.heldDetail,
		accountName,
		projectName: project?.name,
		projectId: agent.projectId,
		backendProfileId,
	});
	const launchModel = presentedModel(launchControls.launchSelection?.presentation);
	const failedTurn = withChosenLogin(turnFailure, agent.provider, accountChoices.choiceOf);
	const limit = useFailureLimit({
		agentId: agent.id,
		provider: agent.provider,
		currentCredentialId: currentAccount?.id,
		model: launchModel,
		pool: accountPool,
		failure: failedTurn,
	});
	// Automatic account suggestions stay inside the recovery group boundary:
	// an account named in a group shares agents only with its group mates,
	// and never across providers (#4643).
	const handoffPool = accountPool.filter(
		(account) =>
			account.id === currentAccount?.id ||
			accountChoices.recoveryGroupAllows(currentAccount?.id, account.id),
	);
	const goOnWithModel = useGoOnWithModel({
		agent,
		limit,
		launch: launchSelection,
		catalogSource,
		busy: launchSelection.switching,
		goOn: useGoOn(agent, turnFailure?.itemId),
	});
	const {
		view: handoffView,
		requestHandoff,
		providerMove,
		providerMoveFailure,
		requestProviderMove,
	} = useUsageLimitHandoff({
		agentId: agent.id,
		backendProfileId,
		provider: agent.provider,
		recovery: pageRecovery,
		held,
		heldDetailText,
		accountMovesLocked,
		currentCredentialId: currentAccount?.id,
		model: launchModel ?? limit?.model,
		pool: handoffPool,
		failure: failedTurn,
		performAccountSwitch,
		...(moveTarget &&
			moveLogins.pool.length > 0 && {
				moveTo: {
					provider: moveTarget,
					pool: moveLogins.pool,
					perform: (credentialId: string) =>
						performAccountSwitch(credentialId, moveTarget),
				},
			}),
	});
	// Its backend's list names the other provider and the time together.
	const resumesOn = useAgentAttention((state) => state.recoveryResumesOn[agent.id]);
	const resumesAtMs = useAgentAttention((state) => state.recoveryWaits[agent.id]);
	const handoffDecision =
		handoffView.kind === "decided" ||
		handoffView.kind === "failed" ||
		handoffView.kind === "continues"
			? handoffView.decision
			: undefined;
	const presentedAccountFailure =
		accountFailure ??
		(handoffView.kind === "failed" ? handoffView.error : undefined);
	// A handled episode no longer offers another account handoff: the move
	// continues its turn, which the conversation's notice says (#2790).
	const openTurnFailure =
		handoffView.kind === "handled" ? undefined : turnFailure;
	useChatPaneActions(
		{
			paneId,
			agentId: agent.id,
			conversationId: agent.conversationId ?? undefined,
			interactionSessionId: profile.interactionSessionId,
		},
		{
			phase: session.phase,
			reconnecting: session.reconnecting,
			activeTurn,
			interrupting: session.interrupting,
			stops: session.page?.stops,
			// Same lock the chat surface passes as `disabled`.
			locked: chatInputLocked,
			accountMovesLocked,
			error:
				handoffView.kind === "failed"
					? handoffView.error
					: "error" in session
						? session.error
						: undefined,
			lastTurnFailure: openTurnFailure?.reason,
			handoffRefusal:
				handoffDecision?.kind === "refused" ? handoffDecision.code : undefined,
			interrupt: session.interrupt,
			handoff: handoffDecision?.kind === "handoff" ? requestHandoff : undefined,
			switchAccount: {
				...Object.fromEntries(
					accountPool
						.filter((account) => account.id !== currentAccount?.id)
						.map((account) => [
							account.id,
							async () => {
								await performAccountSwitch(account.id);
							},
						]),
				),
				// The provider's default login is a target too, but has no id.
				...(currentAccount
					? {
							default: async () => {
								await performAccountSwitch(null);
							},
						}
					: {}),
			},
		},
		runtimeOwnerKey,
	);

	const newConversationOffered = newConversationAvailable && !accountMovesLocked;
	const signInTarget = agentSignIn(
		agent,
		accountChoices,
		project?.kind === "ssh" ? { host: remoteHost } : undefined,
	);
	const signIn = signInTarget?.action;
	const signInLabel = signInTarget?.label ?? null;
	const runtimeRepair = useAgentRuntimeRepair(agent.id, {
		backendProfileId: profile.backendProfileId,
		canSignIn: signIn !== undefined,
		canChooseAccount: supportsAccounts(agent.provider),
	});
	// The pane's own state and actions as one surface: rendered here, and
	// mirrored by the Agent's large window, whose commands run on exactly
	// these handlers under the same locks the controls show.
	const paneSurface: StructuredAgentPaneSurface = {
		presentation: {
			schemaVersion: 1,
			inputLocked: chatInputLocked,
			accountMovesLocked,
			accountBusy,
			accountFailure: boundedPaneText(presentedAccountFailure),
			...(failedAccount && accountFailure !== undefined
				? {
						failedAccountId: failedAccount.accountId,
						...(failedAccount.alternativeId
							? { failedAlternativeAccountId: failedAccount.alternativeId }
							: {}),
					}
				: {}),
			...(waitingAccount && isSwitchUnderWay(presentedAccountFailure)
				? {
						waitingAccountId: waitingAccount.accountId,
						...(waitingAccount.keepsCurrent !== undefined && {
							waitingKeepsCurrent: waitingAccount.keepsCurrent,
						}),
					}
				: {}),
			runtimeSwitchLocked,
			runtimeSwitchBusy: runtimeProfileSwitchBusy,
			newConversation: newConversationOffered,
			conversationFailure: boundedPaneText(conversationFailure),
			recovery: supportsAccounts(agent.provider)
				? {
						switchAccountTarget:
							handoffDecision?.kind === "handoff"
								? handoffDecision.targetName
								: null,
						...(handoffDecision?.kind === "handoff" && { switchAccountTargetId: handoffDecision.targetCredentialId }),
						signIn: signInLabel,
						signInDirectory:
							signIn?.kind === "backend" ? signIn.directory : null,
						answered: handoffView.kind === "handled" && handoffView.answered,
						...(limit && { limit }),
						continuesAtMs:
							handoffView.kind === "continues"
								? ((resumesOn && resumesAtMs) ?? handoffView.atMs)
								: null,
						...(handoffView.kind === "continues" && resumesOn && { continuesOn: resumesOn }),
						held:
							held &&
							(handoffView.kind === "continues" ||
								(handoffView.kind === "failed" &&
									held.reason === "project_accounts"))
								? held
								: null,
						moves: structuredAgentPaneMoves(recoveryRead?.moves),
						goOnWith: providerMove
							? {
									provider: providerMove.provider,
									...(providerMove.named && { account: providerMove.targetName }),
									moving: providerMove.moving === true,
									accountId: providerMove.targetCredentialId,
									accountName:
										moveLogins.choiceOf(providerMove.targetCredentialId)
											?.name ?? providerMove.targetCredentialId,
								}
							: null,
						...(goOnWithModel && {
							goOnWithModel: {
								name: goOnWithModel.name,
								moving: goOnWithModel.moving,
								...(goOnWithModel.waits !== undefined && {
									waits: goOnWithModel.waits,
								}),
								...(goOnWithModel.failed !== undefined && {
									failed: goOnWithModel.failed,
								}),
							},
						}),
						moveFailure: providerMoveFailure
							? {
									provider: providerMoveFailure.provider,
									reason: providerMoveFailureReason(providerMoveFailure.error).slice(0, 4_096),
									failed: providerMoveFailure.failed,
								}
							: null,
					}
				: null,
			runtimeRepair: runtimeRepair?.presentation ?? null,
		},
		run: async (command) => {
			switch (command.kind) {
				case "switch_account":
					if (accountMovesLocked) throw new StructuredAgentPaneRefusal();
					await performAccountSwitch(command.accountId);
					return;
				case "switch_to_terminal": {
					if (runtimeSwitchLocked) throw new StructuredAgentPaneRefusal();
					setProfileBusy(true);
					try {
						await switchToNativeTerminal(
							agent.id,
							command.sourceStopPolicy,
							command.expectedSourceRevision,
						);
					} catch (error) {
						// A refusal crosses to the requesting surface intact, so
						// it can offer to replace an active source.
						const refusal = agentRuntimeTransitionRefusal(error);
						if (refusal) return { kind: "runtime_transition_refused", refusal };
						throw error;
					} finally {
						setProfileBusy(false);
					}
					return;
				}
				case "new_conversation":
					if (!newConversationOffered) throw new StructuredAgentPaneRefusal();
					await launchNewConversation();
					return;
				case "dismiss_conversation_failure":
					setConversationFailure(undefined);
					return;
				case "recovery_switch_account":
					if (handoffDecision?.kind !== "handoff")
						throw new StructuredAgentPaneRefusal();
					await requestHandoff();
					return;
				case "recovery_move_provider":
					if (!providerMove || providerMove.moving)
						throw new StructuredAgentPaneRefusal();
					await requestProviderMove();
					return;
				case "recovery_go_on_with_model":
					if (!goOnWithModel || accountMovesLocked)
						throw new StructuredAgentPaneRefusal();
					goOnWithModel.run();
					return;
				case "resume_runtime_repair":
					if (
						!runtimeRepair?.presentation.steps.includes("resume") ||
						runtimeRepair.presentation.resuming
					)
						throw new StructuredAgentPaneRefusal();
					runtimeRepair.resume();
					return;
				case "open_conversation_holder": {
					const notice = runtimeRepair?.presentation;
					const holder = notice?.conversationHolder ?? notice?.supersededBy;
					if (holder?.agentId !== command.holderId) throw new StructuredAgentPaneRefusal();
					if (largeView) await bringWindowForward();
					await openConversationAgent(holder.agentId, profile.backendProfileId, revealAgent);
					return;
				}
				case "remove_superseded_agent":
					if (runtimeRepair?.presentation.supersededBy?.agentId !== command.holderId)
						throw new StructuredAgentPaneRefusal();
					if (largeView) await bringWindowForward();
					openAgentRemovalDialog(agent);
					return;
				case "sign_in": {
					// A remote backend's login signs in on the surface that asks.
					if (!signIn || !signInLabel || signIn.kind === "backend")
						throw new StructuredAgentPaneRefusal();
					const title = signInLabel;
					if (signIn.kind === "command") {
						openCommandTerminalOn(panelProps.containerApi, {
							title,
							command: signIn.command,
							closeOnSuccess: true,
							onExit: ({ exitCode }) => {
								if (exitCode === 0)
									noteProviderSignedIn(agent.provider, accountChoices.localAccount(credentialReferenceId));
							},
						});
					} else {
						await openTerminal(panelProps.containerApi, {
							kind: "ssh",
							hostId: signIn.host.id,
							hostName: signIn.host.name,
							commandLine: signIn.commandLine,
							title,
						});
					}
					runtimeRepair?.noteSignIn();
					return;
				}
				case "signed_in":
					runtimeRepair?.noteSignIn();
					return;
			}
		},
	};
	useAgentSessionPanePublication(
		paneId,
		paneSurface,
		publishAgentSessionChatPane,
	);
	const paneStatus = <AgentPluginClaimStatus agent={agent} paneId={paneId} />;
	const history = {
		actionLease: historyActionLease,
		activeConversationId: agent.conversationId ?? null,
		activity: chatActivity,
		conversations,
		mutationAllowed: true,
		mutationDisabledTitle: "",
		onError: (error: unknown) => setConversationFailure(String(error)),
		onLoad: () => void loadConversations(),
		onSwitchExisting: async () => {
			throw new Error("structured_conversation_history_requires_sibling");
		},
		paneDesktopId,
		panelId: paneId,
		projectKind: project?.kind,
		resuming: accountMovesLocked,
	};
	if (statusCard) {
		// The pane menu's history entry opens the pane's own hidden control,
		// so it moves into the card with the pane's status.
		return (
			<AgentStatusCard
				agent={agent}
				paneId={paneId}
				view="conversation"
				message={(usual) => (
					<ChatStatusCardMessage
						session={session}
						locked={chatInputLocked || launchSelection.switching}
						fallback={usual}
					/>
				)}
			>
				{paneStatus}
				<AgentConversationHistoryControl
					{...history}
					agent={agent}
					binding={undefined}
				/>
			</AgentStatusCard>
		);
	}
	return (
		<StructuredAgentView
			agent={agent}
			session={session}
			onReady={markReady}
			body={largeView ? <AgentLargeViewSourceProxy {...largeView} /> : undefined}
			runtime={{
				surface: "pane",
				paneId,
				pane: paneSurface,
				presentFork: (forkedAgent) =>
					presentForkInAgentPanelDesktop(
						{ desktopId: paneDesktopId, panelId: paneId },
						forkedAgent,
					),
				projectMove: localAgentProjectMovePort(agent.id),
				confirmManualAccountMove: ({ accountId, targetProviderId, override }) =>
					performAccountSwitch(accountId, targetProviderId, override).then(() => {}),
				// The pane's own project move locks it through its presentation.
				transitioning: false,
				setTransitioning: setProjectMoveBusy,
				paneStatus,
				launchSelection: launchControls.launchSelection,
				composer: { ...launchControls.composer, paneApi: panelProps.api },
				history,
			}}
		/>
	);
}

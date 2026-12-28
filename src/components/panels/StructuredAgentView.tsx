import { type ComponentProps, type ReactNode, useState } from "react";
import type { IDockviewPanelProps } from "dockview-react";
import { AccountsDialog } from "@/components/agents/AccountsDialog";
import type { AgentForkPresenter } from "@/components/agents/AgentContextMenu";
import { AgentConversationHistoryControl } from "@/components/agents/AgentConversationHistoryControl";
import { AgentCredentialSwitcher } from "@/components/agents/AgentCredentialSwitcher";
import { AgentProjectMove } from "@/components/agents/AgentProjectMove";
import { AgentRuntimeProfileSwitch } from "@/components/agents/AgentRuntimeProfileSwitch";
import { ChatFileLinks } from "@/components/agents/chat/ChatFileLinks";
import type { ChatTurnFailureRecovery } from "@/components/agents/chat/ChatTurnFailureActions";
import type { ChatRuntimeRepairView } from "@/components/agents/chat/ChatRuntimeRepairNotice";
import { StructuredAgentChatSurface } from "@/components/agents/chat/StructuredAgentChatSurface";
import type { ChatPaneComposerLaunch } from "@/components/agents/chat/useChatLaunchSelectionOwner";
import { useChatAttachmentTarget } from "@/components/agents/chat/useChatAttachmentTarget";
import { useChatRepairs } from "@/components/agents/chat/useChatRepairs";
import { useAccountServersOffer } from "@/components/agents/useAccountServersOffer";
import { useAgentAccountChoices } from "@/components/agents/useAgentAccountChoices";
import { useBackendSignIn } from "@/components/agents/useBackendSignIn";
import {
	AgentToolbarSurfaceProvider,
	useAgentToolbarControls,
	useAgentToolbarGroupPresentation,
} from "@/components/agents/useAgentToolbarControls";
import { AgentPanelToolbarFrame } from "@/components/panels/AgentPanelToolbarFrame";
import { AgentPanelWindowActions } from "@/components/panels/AgentPanelWindowActions";
import { useStructuredAgentPanelState } from "@/components/panels/useAgentPanelState";
import { Alert } from "@/components/ui/alert";
import { occupiedFolderConflictOffer } from "@/lib/agents/accountSwitchFailure";
import { accountChoiceLabel } from "@/lib/agents/agentAccountChoices";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import {
	agentProjectMoveWaits,
	offersAgentProjectMove,
} from "@/lib/agents/agentProjectMovePort";
import type { AgentProjectMovePort } from "@/lib/agents/agentProjectMoveTypes";
import type { AgentLaunchSelectionSurface } from "@/lib/agents/agentLaunchSelectionSurface";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { resumeChoosesAccountAgain } from "@/lib/agents/chat/agentChatRuntimeRecovery";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import type {
	StructuredAgentPaneCommand,
	StructuredAgentPaneSurface,
} from "@/lib/agents/chat/structuredAgentPaneSurface";
import {
	supportsAccounts,
	supportsStructuredChat,
} from "@/lib/agents/providers";
import { openProviderSignIn } from "@/lib/agents/providerSignIn";
import { t } from "@/lib/i18n";
import { agentRuntimeTransitionRefusalError } from "@/lib/ipc/dureAgentRuntime";
import type { AgentToolbarSurface } from "@/lib/workspace/pane/agentToolbarControls";
import type { Agent } from "@/types";

const WINDOW_ACTION_CONTROL_IDS = [
	"diff-window",
	"source-control-window",
] as const;

/** What differs between the surfaces that render one Chat Agent: where its
 * pane-owned state comes from and where its actions run. The pane passes its
 * own surface; the large window passes the one it mirrors from the pane. */
export interface StructuredAgentViewRuntime {
	readonly surface: AgentToolbarSurface;
	/** Set when the window that owns the pane cannot be reached; every control
	 * that runs there is disabled with this title. */
	readonly sourceUnavailableTitle?: string;
	/** The pane's presentation and commands. */
	readonly pane: StructuredAgentPaneSurface;
	readonly presentFork: AgentForkPresenter;
	readonly projectMove: AgentProjectMovePort;
	/** A move this surface started that the pane's presentation does not
	 * already report. */
	readonly transitioning: boolean;
	setTransitioning(busy: boolean): void;
	/** Pane-only until AGENT_TOOLBAR_CONTROLS offers it on the large window. */
	readonly history?: Omit<
		ComponentProps<typeof AgentConversationHistoryControl>,
		"agent" | "binding"
	>;
	/** Pane presence indicators that are not toolbar controls. */
	readonly paneStatus?: ReactNode;
	/** The pane's launch pills: its own, or followed in its large window
	 * (#2718). None while the source pane offers none. */
	readonly launchSelection?: AgentLaunchSelectionSurface;
	/** Composer inputs only the pane owns. */
	readonly composer?: ChatPaneComposerLaunch & {
		readonly paneApi: IDockviewPanelProps["api"];
	};
}

/** A Chat Agent's toolbar, conversation and recoveries, rendered by its pane
 * and by its large window. Which controls render, in which order and under
 * which capability checks is decided once, here, for both. */
export function StructuredAgentView(props: {
	agent: Agent;
	session: AgentChatSessionView;
	runtime: StructuredAgentViewRuntime;
	onReady?: () => void;
	/** Replaces the conversation, as the pane does while its large window
	 * presents it. */
	body?: ReactNode;
}) {
	return (
		<AgentToolbarSurfaceProvider value={props.runtime.surface}>
			<ChatFileLinks agent={props.agent}>
				<StructuredAgentViewContent {...props} />
			</ChatFileLinks>
		</AgentToolbarSurfaceProvider>
	);
}

function StructuredAgentViewContent({
	agent,
	session,
	runtime,
	onReady,
	body,
}: {
	agent: Agent;
	session: AgentChatSessionView;
	runtime: StructuredAgentViewRuntime;
	onReady?: () => void;
	body?: ReactNode;
}) {
	const runtimeOwnerKey = agentRuntimePresentationOwnerKey(agent);
	const { project, accounts, sshHosts } = useStructuredAgentPanelState(agent);
	const attachmentTarget = useChatAttachmentTarget(agent);
	const toolbarControls = useAgentToolbarControls();
	const windowActionsPresentation = useAgentToolbarGroupPresentation(
		WINDOW_ACTION_CONTROL_IDS,
	);
	const [accountsOpen, setAccountsOpen] = useState(false);
	const [accountMenuOpen, setAccountMenuOpen] = useState(false);
	const accountChoices = useAgentAccountChoices(
		agent,
		{ accounts, project },
		accountMenuOpen,
	);
	// Failures of commands this surface sent that the pane does not present
	// itself, such as one that never reached the pane's window.
	const [localFailure, setLocalFailure] = useState<{
		readonly scope: "account" | "conversation";
		readonly message: string;
	}>();
	const { presentation, run } = runtime.pane;
	const repairs = useChatRepairs(agent.id, session.page);
	const { sourceUnavailableTitle } = runtime;
	const locked = runtime.transitioning || sourceUnavailableTitle !== undefined;
	const send = (
		command: StructuredAgentPaneCommand,
		scope: "account" | "conversation",
		through = (go: () => Promise<unknown>) => go(),
	) => {
		setLocalFailure(undefined);
		void through(() => run(command)).catch((error: unknown) =>
			setLocalFailure({
				scope,
				message: error instanceof Error ? error.message : String(error),
			}),
		);
	};

	const currentAccount = accountChoices.current(
		agentCredentialReferenceId(agent),
	);
	const { backend } = accountChoices;
	const servers = useAccountServersOffer({
		agentId: agent.id,
		provider: agent.provider,
		accounts: accountChoices.choices,
		currentId: agentCredentialReferenceId(agent) ?? null,
		enabled: !backend && project?.kind === "local",
		open: accountMenuOpen,
	});
	const remoteHost =
		project?.kind === "ssh"
			? sshHosts.find((host) => host.id === project.sshHostId)
			: undefined;
	const hostName = remoteHost?.name ?? backend?.profileId;
	const signInDirectory = presentation.recovery?.signInDirectory;
	const signIn = useBackendSignIn({
		provider: agent.provider,
		backend,
		server: hostName,
		accounts: accountChoices.choices,
		onSignedIn: (account) => {
			// The pane's parked change can go on once its own login is back.
			if (
				presentation.runtimeRepair &&
				account &&
				account.directory === signInDirectory
			)
				send({ kind: "signed_in" }, "conversation");
		},
	});
	// A named login of a remote backend signs in again in this surface's
	// dialog; the pane runs every other sign-in in a terminal.
	const runSignIn = () => {
		if (signInDirectory && currentAccount && signIn.open)
			signIn.open({
				name: accountChoiceLabel(currentAccount),
				directory: signInDirectory,
			});
		else send({ kind: "sign_in" }, "conversation");
	};
	// The account a failed switch was moving to signs in here when it is on
	// this computer (#2662).
	const failedTarget =
		!backend && project?.kind === "local" && presentation.failedAccountId
			? accountChoices.localAccount(presentation.failedAccountId)
			: undefined;
	const signInTarget = failedTarget && {
		name: failedTarget.name,
		signIn: () =>
			openProviderSignIn(agent.provider, failedTarget.name, failedTarget),
	};
	const accountFailure =
		presentation.accountFailure ??
		(localFailure?.scope === "account" ? localFailure.message : undefined);
	const manageAccounts = backend ? undefined : () => setAccountsOpen(true);
	const folderConflict = occupiedFolderConflictOffer({
		failure: accountFailure,
		currentAccountId: currentAccount?.id ?? agentCredentialReferenceId(agent),
		targetAccountId: presentation.failedAccountId,
		alternativeId: presentation.failedAlternativeAccountId,
		choiceOf: accountChoices.choiceOf,
		addAccount: manageAccounts ?? signIn.actions?.add,
	});
	const conversationFailure =
		(localFailure?.scope === "conversation"
			? localFailure.message
			: undefined) ?? presentation.conversationFailure;
	const dismissConversationFailure = () => {
		if (localFailure?.scope === "conversation") {
			setLocalFailure(undefined);
			return;
		}
		send({ kind: "dismiss_conversation_failure" }, "conversation");
	};

	// The pane runs Resume; another account is this surface's own
	// account menu, whose choice the pane runs as a repair onto that account.
	const runtimeRepair: ChatRuntimeRepairView | undefined =
		presentation.runtimeRepair
			? {
					...presentation.runtimeRepair,
					signInLabel: presentation.recovery?.signIn ?? undefined,
					run: (step) => {
						if (step === "choose_account") setAccountMenuOpen(true);
						else if (step === "sign_in") runSignIn();
						else send({ kind: "resume_runtime_repair" }, "conversation");
					},
				}
			: undefined;
	const recovery: ChatTurnFailureRecovery | undefined = presentation.recovery
		? {
				// The pane's own switch to the account the handoff policy chose
				// from fresh observed usage — never the global active account.
				...(presentation.recovery.switchAccountTarget
					? {
							switchAccount: {
								targetName: presentation.recovery.switchAccountTarget,
								run: () =>
									send({ kind: "recovery_switch_account" }, "account"),
							},
						}
					: {}),
				manageAccounts: () => setAccountsOpen(true),
				...(presentation.recovery.answered ? { answered: true } : {}),
				...(presentation.recovery.limit
					? { limit: presentation.recovery.limit }
					: {}),
				...repairs,
				...(presentation.recovery.continuesAtMs !== null
					? { continuesAtMs: presentation.recovery.continuesAtMs }
					: {}),
				...(presentation.recovery.held
					? { held: presentation.recovery.held }
					: {}),
				...(presentation.recovery.moves.length
					? {
							moves: new Map(
								presentation.recovery.moves.map((move) => [
									move.failureItemId,
									move,
								]),
							),
						}
					: {}),
				...(presentation.recovery.signIn
					? {
							signIn: {
								label: presentation.recovery.signIn,
								run: runSignIn,
							},
						}
					: {}),
				...(presentation.recovery.goOnWith
					? {
							goOnWith: {
								...presentation.recovery.goOnWith,
								run: () => send({ kind: "recovery_move_provider" }, "account"),
							},
						}
					: {}),
				...(presentation.recovery.goOnWithModel
					? {
							goOnWithModel: {
								...presentation.recovery.goOnWithModel,
								run: () =>
									send({ kind: "recovery_go_on_with_model" }, "conversation"),
							},
						}
					: {}),
				...(presentation.recovery.moveFailure
					? { moveFailure: presentation.recovery.moveFailure }
					: {}),
			}
		: undefined;

	return (
		<div className="flex h-full flex-col">
			<AgentPanelToolbarFrame agent={agent} hmux presentFork={runtime.presentFork}>
				{runtime.paneStatus}
				{supportsStructuredChat(agent.provider) &&
					supportsAccounts(agent.provider) &&
					toolbarControls.visible("account", {
						mustShow:
							!!accountFailure ||
							!!presentation.runtimeRepair?.steps.includes("choose_account"),
					}) &&
					toolbarControls.slot(
						"account",
						<AgentCredentialSwitcher
							model={runtime.launchSelection?.presentation.loaded ? runtime.launchSelection.presentation.model : null}
							agentId={agent.id}
							provider={agent.provider}
							open={accountMenuOpen}
							onOpenChange={setAccountMenuOpen}
							accounts={accountChoices.choices}
							currentAccount={currentAccount}
							accountsLoading={!!backend?.loading}
							accountsFailure={backend?.failed ? backend : undefined}
							accountsChecking={!!backend?.observing}
							signIn={signIn.actions}
							servers={servers.offer}
							followsGlobal={false}
							failure={accountFailure}
							waitingAccountId={presentation.waitingAccountId}
							waitingKeepsCurrent={presentation.waitingKeepsCurrent}
							signInTarget={signInTarget}
							folderConflict={folderConflict}
							hostName={hostName}
							accountBusy={presentation.accountBusy}
							allowCurrentAccountReselect={
								session.phase !== "ready" || resumeChoosesAccountAgain(session)
							}
							disabled={presentation.accountMovesLocked || locked}
							disabledTitle={sourceUnavailableTitle ?? t("common.paneAccount")}
							onSwitch={(accountId) =>
								send({ kind: "switch_account", accountId }, "account", (go) =>
									accountChoices.choiceOf(accountId)?.blocked
										? go()
										: servers.switchTo(accountId, go),
								)
							}
							onApplyNow={() => {}}
							onCancel={() => {}}
							// Accounts added here never reach a remote backend's host.
							onManageAccounts={manageAccounts}
						/>,
					)}
				{supportsStructuredChat(agent.provider) &&
					toolbarControls.visible("view-switch") &&
					toolbarControls.slot(
						"view-switch",
						<AgentRuntimeProfileSwitch
							key={`runtime-profile:${runtimeOwnerKey}`}
							target="terminal"
							disabled={presentation.runtimeSwitchLocked || locked}
							disabledTitle={
								sourceUnavailableTitle ??
								(presentation.runtimeSwitchBusy ? t("common.loading") : undefined)
							}
							onSwitch={async (sourceStopPolicy, expectedSourceRevision) => {
								const outcome = await run({
									kind: "switch_to_terminal",
									sourceStopPolicy,
									...(expectedSourceRevision !== undefined
										? { expectedSourceRevision }
										: {}),
								});
								// The pane's refusal, as its own control would see it.
								if (outcome?.kind === "runtime_transition_refused")
									throw agentRuntimeTransitionRefusalError(outcome.refusal);
							}}
						/>,
					)}
				{offersAgentProjectMove(agent) &&
					toolbarControls.visible("project-move") &&
					toolbarControls.slot(
						"project-move",
						<AgentProjectMove
							key={`project-move:${runtimeOwnerKey}`}
							port={runtime.projectMove}
							disabled={
								presentation.accountMovesLocked ||
								locked ||
								agentProjectMoveWaits(agent)
							}
							disabledTitle={sourceUnavailableTitle}
							onBusyChange={runtime.setTransitioning}
						/>,
					)}
				<AgentPanelWindowActions
					agent={agent}
					project={project}
					presentation={windowActionsPresentation}
				/>
				{runtime.history &&
					toolbarControls.visible("conversation-history") &&
					toolbarControls.slot(
						"conversation-history",
						<AgentConversationHistoryControl
							key={`conversation-history:${runtimeOwnerKey}`}
							{...runtime.history}
							agent={agent}
							binding={undefined}
						/>,
					)}
			</AgentPanelToolbarFrame>
			<div className="relative min-h-0 flex-1">
				{body ?? (
					<StructuredAgentChatSurface
						session={session}
						paneApi={runtime.composer?.paneApi}
						disabled={presentation.inputLocked || locked}
						attachmentTarget={attachmentTarget}
						launchSelection={runtime.launchSelection}
						replacing={runtime.composer?.replacing}
						onSubmittingChange={runtime.composer?.onSubmittingChange}
						onReady={onReady}
						onNewConversation={
							presentation.newConversation && !locked
								? () => send({ kind: "new_conversation" }, "conversation")
								: undefined
						}
						recovery={recovery}
						runtimeRepair={runtimeRepair}
					/>
				)}
				{conversationFailure && (
					<Alert
						surface="dock"
						className="absolute inset-x-2 top-2 z-20"
						dismiss={{
							label: t("common.close"),
							onClick: dismissConversationFailure,
						}}
					>
						<span className="min-w-0 flex-1">{conversationFailure}</span>
					</Alert>
				)}
			</div>
			{accountsOpen && (
				<AccountsDialog onClose={() => setAccountsOpen(false)} />
			)}
			{signIn.dialog}
		</div>
	);
}

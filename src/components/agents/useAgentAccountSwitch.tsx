import { type ComponentProps, type ReactNode, useState } from "react";
import { AccountSharingDialog } from "@/components/agents/AccountSharingDialog";
import { AccountsDialog } from "@/components/agents/AccountsDialog";
import type { AgentCredentialSwitcher } from "@/components/agents/AgentCredentialSwitcher";
import { type AgentAccountChoices, useAgentAccountChoices } from "@/components/agents/useAgentAccountChoices";
import { useBackendSignIn } from "@/components/agents/useBackendSignIn";
import { useRuntimeOwnedValue } from "@/components/agents/useRuntimeOwnedValue";
import { KeepWhole } from "@/components/common/KeepWhole";
import { useNativeAgentToolbarState } from "@/components/panels/useAgentPanelState";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import {
	type AccountToShare,
	readAccountsToShare,
} from "@/lib/agents/accountConversationSharing";
import {
	accountSwitchFailureSentence,
	isOccupiedFolderFailure,
	isParkedSwitch,
	isSharingNotAgreed,
	isSwitchNotFailed,
	isSwitchReplaceable,
	isSwitchUnderWay,
	isTargetSignedOut,
	missingLoginFailure,
	occupiedFolderAlternative,
	occupiedFolderConflictOffer,
} from "@/lib/agents/accountSwitchFailure";
import { accountChoiceLabel } from "@/lib/agents/agentAccountChoices";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import { pendingAccountSwitch } from "@/lib/agents/agentRuntimeAtRest";
import { backgroundWorkSession } from "@/lib/agents/chat/backgroundWork";
import { evaluateAgentProviderMutation } from "@/lib/agents/agentProviderMutationPolicy";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { agentRuntimeTransitionBackendProfileId } from "@/lib/agents/agentRuntimeProfileSwitch";
import { credentialSwitchFailureDescription } from "@/lib/agents/credentialSwitchFailureDescription";
import {
	backendKeepsCurrentLogin,
	keptLoginOf,
} from "@/lib/agents/keepCurrentLogin";
import {
	type CredentialProfileRecovery,
	runCredentialSwitchWithFeedback,
} from "@/lib/agents/credentialSwitchRecovery";
import {
	managedCredentialSwitchFailureMessage,
	managedCredentialSwitchIdentityBlock,
	usesBackendCredentialSwitch,
} from "@/lib/agents/freshCredentialSwitch";
import {
	supportsAccounts,
	supportsStructuredChat,
} from "@/lib/agents/providers";
import { openProviderSignIn } from "@/lib/agents/providerSignIn";
import { keepsToSystemLogin } from "@/lib/agents/windowsLimits";
import { t } from "@/lib/i18n";
import { DureAgentRuntimeSourceActiveError } from "@/lib/ipc/dureAgentRuntime";
import {
	authorizeManualMoveOutsideProjectAccounts,
	isProjectAccountsNoKey,
	keptForProjects,
	isProjectAccountsNotAllowed,
	PROVIDER_DEFAULT_ACCOUNT_ID,
	type ProjectAccountsManualMoveOverrideV1,
	projectAccountsGoesByOtherApp,
} from "@/lib/ipc/dureProjectAccounts";
import { isMainWindow } from "@/lib/workspace/window/windows";
import type { TerminalPaneBindingV1 } from "@/lib/terminal/terminalBinding";
import { type AccountProfile, type Agent, PROVIDERS } from "@/types";

/** Where a surface runs an Agent's credential moves. */
export interface AgentAccountPort {
	switch(
		accountId: string | null,
		options?: {
			shareConversations?: true;
			projectAccountsOverride?: ProjectAccountsManualMoveOverrideV1;
			stopAtRevision?: number;
			/** End the switch that waits by keeping this, the login the agent
			 * still runs on (#3836). */
			keepCurrentLogin?: true;
		},
	): Promise<unknown>;
	applyPending(): Promise<unknown>;
	cancelPending(): Promise<unknown>;
	/** The pane also opens the account menu from its sign-in recovery. */
	readonly menu?: { open: boolean; onOpenChange(open: boolean): void };
	/** Signs an account of this computer in where the surface shows it; in a
	 * pane of the active Space without it. */
	signIn?(account: AccountProfile): void;
	/** SSH host sign-in and copy open a terminal in the pane's own dock. */
	readonly remote?: {
		readonly hostName?: string;
		readonly busy: boolean;
		openLogin(account: AccountProfile): void;
		copyToHost(account: AccountProfile): void;
	};
}

export interface AgentAccountSwitch {
	/** The switcher's props, or none for a provider without accounts. */
	readonly switcher?: ComponentProps<typeof AgentCredentialSwitcher>;
	/** Whether the backend's recovery groups permit an automatic move/choice
	 * from `sourceId` (or default when absent) to `targetId`. */
	recoveryGroupAllows(
		sourceId: string | undefined,
		targetId: string,
	): boolean;
	/** The agent's own logins, for a move to another provider (#2857). */
	readonly own: Pick<AgentAccountChoices, "backend" | "inRecoveryGroup">;
	/** A pending switch, a failure or an open menu keeps the control shown. */
	readonly mustShow: boolean;
	/** The accounts dialog the switcher opens, while it is open. */
	readonly dialog: ReactNode;
	readonly confirmation?: ReactNode;
	/** The switcher's account any ID of its login names. */
	readonly choiceOf: AgentAccountChoices["choiceOf"];
}

/** A switch that waits for the person to agree that accounts share. */
interface SharingRequest {
	readonly accountId: string | null;
	readonly accounts: readonly AccountToShare[];
	readonly busy?: boolean;
	readonly failure?: string;
}

/** One Agent's account control, wherever it is drawn: the pane's toolbar,
 * its large window or the Work detail. The surface supplies where the moves
 * run (`port`) and its own transition lock; which account is current, what a
 * switch may do, and how a failure or a recovery is reported are decided
 * here once. Failure, recovery and dialog state belong to the Agent's
 * runtime presentation, so every surface showing it agrees. */
export function useAgentAccountSwitch({
	agent,
	binding,
	port,
	transitioning,
	setTransitioning,
	sourceUnavailableTitle,
}: {
	agent: Agent;
	binding: TerminalPaneBindingV1 | undefined;
	port: AgentAccountPort;
	transitioning: boolean;
	setTransitioning(busy: boolean): void;
	sourceUnavailableTitle?: string;
}): AgentAccountSwitch {
	const runtimeOwnerKey = agentRuntimePresentationOwnerKey(agent);
	const { accounts, project, agentRuntimeState, getAgentById } =
		useNativeAgentToolbarState(agent);
	// The menu reads a remote backend's logins as it opens, so its open state
	// is known here even where the surface does not control it.
	const [ownMenuOpen, setOwnMenuOpen] = useState(false);
	const menu = port.menu ?? { open: ownMenuOpen, onOpenChange: setOwnMenuOpen };
	const accountMenuOpen = menu.open;
	const accountChoices = useAgentAccountChoices(
		agent,
		{ accounts, project },
		accountMenuOpen,
	);
	const [ownedAccountsOpen, setAccountsOpen] =
		useRuntimeOwnedValue<boolean>(runtimeOwnerKey);
	const accountsOpen = ownedAccountsOpen ?? false;
	const [accountRecovery, setAccountRecovery] =
		useRuntimeOwnedValue<CredentialProfileRecovery>(runtimeOwnerKey);
	// What a switch asked and how it failed is about this session. Switching
	// reads the agent's runtime record first, which can complete it, and both
	// must outlive that.
	const sessionKey =
		binding?.runtime === "hmux_managed_v1"
			? `${agent.id}\u0000${agent.sessionId}`
			: runtimeOwnerKey;
	const [accountFailure, setAccountFailure] =
		useRuntimeOwnedValue<string>(sessionKey);
	// The account a switch the backend already admitted waits for, while
	// the failure says it is under way (#2662), and whether choosing the
	// account the agent still runs on keeps it (#3836).
	const [waitingAccount, setWaitingAccount] = useRuntimeOwnedValue<{
		accountId: string | null;
		/** Unset after a switch that couldn't end that way, such as Stop and
		 * switch; false when the agent's backend needs an update for it. */
		keepsCurrent?: boolean;
	}>(sessionKey);
	const [remoteRecoveryAccount, setRemoteRecoveryAccount] =
		useRuntimeOwnedValue<AccountProfile>(runtimeOwnerKey);
	// Target & backend-suggested alternative account for an occupied-folder
	// refusal (#3530), so the menu can offer switching to the next usable
	// account beside signing in separately.
	const [occupiedConflict, setOccupiedConflict] = useRuntimeOwnedValue<{
		targetId: string | null;
		alternativeId?: string;
	}>(sessionKey);

	const [sharing, setSharing] =
		useRuntimeOwnedValue<SharingRequest>(sessionKey);
	const [busyChat, setBusyChat] = useRuntimeOwnedValue<{
		accountId: string | null;
		revision: number;
		agreed?: SharingRequest;
		projectAccountsOverride?: ProjectAccountsManualMoveOverrideV1;
	}>(runtimeOwnerKey);
	const [outsideProject, setOutsideProject] = useRuntimeOwnedValue<{
		keptFor?: string;
		accountId: string | null;
		agreed?: SharingRequest;
		stopAtRevision?: number;
		busy?: boolean;
		otherApp?: boolean;
	}>(runtimeOwnerKey);

	const sourceUnavailable = sourceUnavailableTitle !== undefined;
	const backendSwitch = usesBackendCredentialSwitch(agent);
	const credentialMutation = evaluateAgentProviderMutation(
		binding,
		"credential",
	);
	const standaloneMutationMessage = t("common.standaloneProviderSwapBlocked");

	const effectiveAccountId = agentCredentialReferenceId(agent) ?? null;
	const currentAccount = accountChoices.current(effectiveAccountId);
	// A change that keeps its account is not drawn here: the launch pills and
	// the View control present those.
	const pendingCredentialSwitch = pendingAccountSwitch(agent);
	// Over SSH without a backend a provider with Chat still moves its
	// conversation; one that finds it by its account can't, Chat or not.
	const identityBlock =
		!backendSwitch &&
		(!supportsStructuredChat(agent.provider) ||
			PROVIDERS[agent.provider].accountsThroughDure === true)
			? managedCredentialSwitchIdentityBlock(agent, agentRuntimeState)
			: undefined;
	const openAccountRecovery = (recovery: CredentialProfileRecovery) => {
		setAccountFailure(undefined);
		setAccountRecovery(recovery);
		setAccountsOpen(true);
	};
	// Say why it was blocked: waiting for the first message and a conflict the
	// user must resolve are different states.
	const reportAccountFailure = (
		error: unknown,
		targetAccountId?: string | null,
	) => {
		// A switch that didn't fail keeps its code, which the switcher reads as
		// a waiting or unconfirmed switch rather than a failed one, and so does
		// one kept for a login whose folder is missing, which it offers the
		// accounts for, or for an account signed out, which it offers that
		// account's sign-in for (#2662), or an occupied target folder, which
		// offers the next usable account and separate sign-in (#3530).
		if (isOccupiedFolderFailure(error)) {
			setOccupiedConflict({
				targetId: targetAccountId ?? null,
				alternativeId: occupiedFolderAlternative(error),
			});
			const sentence = accountSwitchFailureSentence(
				error,
				targetAccountId !== undefined
					? nameOfAccount(targetAccountId)
					: undefined,
			);
			setAccountFailure(
				error instanceof Error &&
					error.message.startsWith("account_switch_folder_in_use:")
					? error.message
					: sentence
						? `account_switch_folder_in_use: ${sentence}`
						: error instanceof Error
							? error.message
							: String(error),
			);
			return;
		}
		setOccupiedConflict(undefined);
		if (
			isSwitchNotFailed(error) ||
			missingLoginFailure(error) ||
			isTargetSignedOut(error)
		) {
			setAccountFailure(error instanceof Error ? error.message : String(error));
			return;
		}
		const worded = accountSwitchFailureSentence(error);
		if (worded) {
			setAccountFailure(worded);
			return;
		}
		if (backendSwitch) {
			setAccountFailure(error instanceof Error ? error.message : String(error));
			return;
		}
		setAccountFailure(
			managedCredentialSwitchFailureMessage(getAgentById(agent.id), error),
		);
	};
	const whileTransitioning = async (action: () => Promise<unknown>) => {
		setTransitioning(true);
		try {
			await action();
		} finally {
			setTransitioning(false);
		}
	};
	const runAccountSwitch = (
		accountId: string | null,
		agreed?: SharingRequest,
		stopAtRevision?: number,
		projectAccountsOverride?: ProjectAccountsManualMoveOverrideV1,
		retriedWithKey = false,
	) => {
		// The account the agent runs on, chosen where the menu offered to stay
		// on it, ends the switch that waits: it never switches (#3836).
		const kept = keptLoginOf({
			pickedId: accountId,
			referenceId: effectiveAccountId,
			current: currentAccount,
			waiting: waitingAccount,
			underWay: isSwitchReplaceable(accountFailure),
		});
		// Whether a plain switch that comes back under way can end that way:
		// read while the switch still shows as running.
		let keepsCurrent: boolean | undefined;
		setBusyChat(undefined);
		setOutsideProject(undefined);
		setAccountFailure(undefined);
		setOccupiedConflict(undefined);
		setSharing(
			stopAtRevision === undefined && agreed
				? { ...agreed, busy: true, failure: undefined }
				: undefined,
		);
		setRemoteRecoveryAccount(undefined);
		// A login on a remote backend has no folder here: nothing to repair
		// or sign in on this computer's side.
		const localTarget = accountChoices.localAccount(accountId);
		void runCredentialSwitchWithFeedback({
			execute: async () => {
				if (!credentialMutation.allowed) {
					throw new Error(standaloneMutationMessage);
				}
				if (accountId && !accountChoices.choiceOf(accountId)) {
					throw new Error("credential_reference_unavailable");
				}
				await whileTransitioning(async () => {
					try {
						if (kept !== undefined) {
							await port.switch(kept, { keepCurrentLogin: true });
							return;
						}
						if (stopAtRevision !== undefined) {
							await port.switch(accountId, {
								stopAtRevision,
								...(agreed && { shareConversations: true }),
								...(projectAccountsOverride && { projectAccountsOverride }),
							});
							return;
						}
						const options = {
							...(agreed && { shareConversations: true as const }),
							...(projectAccountsOverride && { projectAccountsOverride }),
						};
						await (Object.keys(options).length > 0
							? port.switch(accountId, options)
							: port.switch(accountId));
						setSharing(undefined);
					} catch (error) {
						if (isSwitchUnderWay(error) && stopAtRevision === undefined) {
							keepsCurrent = await backendKeepsCurrentLogin(
								agentRuntimeTransitionBackendProfileId(agent, project),
							);
						}
						if (!isSharingNotAgreed(error)) throw error;
						// Nothing was stopped or queued: ask, then switch again.
						const accounts = await readAccountsToShare(agent, accountId, {
							refused: true,
						});
						if (accounts.length === 0) throw error;
						setSharing({ accountId, accounts });
					}
				});
			},
			account: localTarget,
			onRecovery: (recovery) => {
				setSharing(undefined);
				setRemoteRecoveryAccount(localTarget);
				openAccountRecovery(recovery);
			},
			onFailure: (error) => {
				if (
					isProjectAccountsNotAllowed(error) &&
					projectAccountsOverride === undefined
				) {
					setSharing(undefined);
					if (!isMainWindow()) {
						setAccountFailure(t("agents.projectAccounts.mainWindowOnly"));
						return;
					}
					setOutsideProject({
						accountId,
						agreed,
						stopAtRevision,
						keptFor: keptForProjects(error),
					});
					return;
				}
				if (projectAccountsOverride !== undefined) {
					const profileId =
						agentRuntimeTransitionBackendProfileId(agent, project) ?? "local";
					if (
						profileId !== "local" &&
						!retriedWithKey &&
						isProjectAccountsNoKey(error)
					) {
						void confirmOutsideProject(
							{ accountId, agreed, stopAtRevision },
							{ installKey: true, retriedWithKey: true },
						);
						return;
					}
					if (projectAccountsGoesByOtherApp(error)) {
						setOutsideProject({
							accountId,
							agreed,
							stopAtRevision,
							otherApp: true,
						});
						return;
					}
				}
				if (
					agent.interactionProfile?.kind === "structured_protocol" &&
					stopAtRevision === undefined &&
					error instanceof DureAgentRuntimeSourceActiveError &&
					error.waitable &&
					error.expectedSourceRevision !== undefined
				) {
					setSharing(undefined);
					setBusyChat({
						accountId,
						revision: error.expectedSourceRevision,
						agreed,
						projectAccountsOverride,
					});
					return;
				}
				// A switch that didn't fail closes the sharing dialog that asked
				// for it, and the switcher says what became of it.
				if (agreed && isSwitchNotFailed(error)) setSharing(undefined);
				else if (agreed) {
					// Said where the person is looking, and where they can try again.
					const text = error instanceof Error ? error.message : String(error);
					setSharing({
						...agreed,
						failure: credentialSwitchFailureDescription(text) ?? text,
					});
					// A stopped agent still says why once the dialog is closed.
					if (!isParkedSwitch(error)) return;
				}
				setRemoteRecoveryAccount(localTarget);
				setWaitingAccount(
					isSwitchUnderWay(error)
						? { accountId, ...(keepsCurrent !== undefined && { keepsCurrent }) }
						: undefined,
				);
				reportAccountFailure(error, accountId);
			},
		}).then((outcome) => {
			if (outcome === "completed") setRemoteRecoveryAccount(undefined);
		});
	};
	const confirmOutsideProject = async (
		pending: {
			accountId: string | null;
			agreed?: SharingRequest;
			stopAtRevision?: number;
		},
		options?: {
			installKey?: boolean;
			replace?: boolean;
			retriedWithKey?: boolean;
		},
	) => {
		setOutsideProject({ ...pending, busy: true });
		try {
			const profileId =
				agentRuntimeTransitionBackendProfileId(agent, project) ?? "local";
			const override = await authorizeManualMoveOutsideProjectAccounts(
				profileId,
				agent.id,
				{
					kind: "account",
					providerId: agent.provider,
					accountId: pending.accountId ?? PROVIDER_DEFAULT_ACCOUNT_ID,
				},
				{ installKey: options?.installKey, replace: options?.replace },
			);
			runAccountSwitch(
				pending.accountId,
				pending.agreed,
				pending.stopAtRevision,
				override,
				options?.retriedWithKey === true,
			);
		} catch (error) {
			if (projectAccountsGoesByOtherApp(error)) {
				setOutsideProject({ ...pending, otherApp: true });
				return;
			}
			setOutsideProject(undefined);
			reportAccountFailure(error, pending.accountId);
		}
	};
	const nameOfAccount = (accountId: string | null) => {
		const choice = accountChoices.current(accountId);
		return choice
			? accountChoiceLabel(choice)
			: (accountId ?? t("agents.account.defaultCli"));
	};
	const applyPendingAccountSwitch = () => {
		setAccountFailure(undefined);
		void runCredentialSwitchWithFeedback({
			execute: () => whileTransitioning(() => port.applyPending()),
			account: accountChoices.localAccount(
				pendingCredentialSwitch?.targetCredentialId,
			),
			onRecovery: openAccountRecovery,
			onFailure: reportAccountFailure,
		});
	};
	const cancelPendingAccountSwitch = () => {
		setAccountFailure(undefined);
		void port.cancelPending().catch(reportAccountFailure);
	};
	const { backend } = accountChoices;
	const hostName = port.remote?.hostName ?? backend?.profileId;
	const signIn = useBackendSignIn({
		provider: agent.provider,
		backend,
		server: hostName,
		accounts: accountChoices.choices,
	});
	const hostAccount =
		remoteRecoveryAccount ?? accountChoices.localAccount(effectiveAccountId);
	const hostActions =
		port.remote?.hostName && hostAccount
			? {
					account: hostAccount,
					login: (account: AccountProfile) => port.remote?.openLogin(account),
					copy: (account: AccountProfile) => port.remote?.copyToHost(account),
				}
			: undefined;
	// The account a failed switch was moving to signs in here when it is on
	// this computer; an SSH Host's is signed in there, by its host actions.
	const signInTarget =
		!backend && !port.remote && remoteRecoveryAccount
			? {
					name: remoteRecoveryAccount.name,
					signIn: () =>
						port.signIn
							? port.signIn(remoteRecoveryAccount)
							: openProviderSignIn(
									agent.provider,
									remoteRecoveryAccount.name,
									remoteRecoveryAccount,
								),
				}
			: undefined;

	const manageAccounts = !backend && !keepsToSystemLogin(agent.provider)
		? () => {
				setAccountRecovery(undefined);
				setAccountsOpen(true);
			}
		: undefined;
	const folderConflict = occupiedFolderConflictOffer({
		failure: accountFailure,
		currentAccountId: currentAccount?.id ?? effectiveAccountId,
		targetAccountId: occupiedConflict?.targetId,
		alternativeId: occupiedConflict?.alternativeId,
		choiceOf: accountChoices.choiceOf,
	});

	const otherAppServer =
		hostName ?? agentRuntimeTransitionBackendProfileId(agent, project) ?? "";
	const otherAppQuestion = t("settings.projectAccounts.otherApp", {
		server: otherAppServer,
	});

	return {
		choiceOf: accountChoices.choiceOf,
		confirmation: outsideProject ? (
			<InlineConfirmRow
				wholeQuestion
				confirmVariant="default"
				busy={outsideProject.busy}
				question={
					outsideProject.otherApp
						? otherAppQuestion
						: t(outsideProject.keptFor ? "settings.accountKeep.move" : "agents.projectAccounts.switchConfirm", {
								projects: outsideProject.keptFor ?? "",
								account: nameOfAccount(outsideProject.accountId),
								project: project?.name ?? agent.projectId,
								agent: agentDisplayName(agent),
							})
				}
				confirmLabel={
					outsideProject.otherApp
						? t("agents.projectAccounts.replaceAndSwitch")
						: t("work.new.switchAccount", {
								account: nameOfAccount(outsideProject.accountId),
							})
				}
				onCancel={() => setOutsideProject(undefined)}
				onConfirm={() =>
					void confirmOutsideProject(outsideProject, {
						replace: outsideProject.otherApp === true,
					})
				}
			>
				{outsideProject.otherApp ? (
					<KeepWhole text={otherAppQuestion} name={otherAppServer} />
				) : undefined}
			</InlineConfirmRow>
		) : (
			busyChat && (
				<InlineConfirmRow
					wholeQuestion
					question={`${t("agents.runtime.discardSourceTitle", {
						target: nameOfAccount(busyChat.accountId),
					})} ${t("agents.runtime.discardSourceDescription")}`}
					confirmLabel={t("agents.runtime.discardSourceAction")}
					onCancel={() => setBusyChat(undefined)}
					onConfirm={() =>
						runAccountSwitch(
							busyChat.accountId,
							busyChat.agreed,
							busyChat.revision,
							busyChat.projectAccountsOverride,
						)
					}
				/>
			)
		),
		switcher: supportsAccounts(agent.provider)
			? {
					agentId: agent.id,
					workSession: backgroundWorkSession(agent.runtimeBinding),
					provider: agent.provider,
					open: menu.open,
					onOpenChange: menu.onOpenChange,
					accounts: accountChoices.choices,
					currentAccount,
					accountsLoading: !!backend?.loading,
					...(backend?.failed ? { accountsFailure: backend } : {}),
					accountsChecking: !!backend?.observing,
					signIn: signIn.actions,
					followsGlobal: false,
					pending: pendingCredentialSwitch,
					failure: accountFailure,
					waitingAccountId: waitingAccount?.accountId,
					waitingKeepsCurrent: waitingAccount?.keepsCurrent,
					hostName,
					accountBusy: port.remote?.busy ?? false,
					disabled:
						transitioning ||
						sourceUnavailable ||
						!credentialMutation.allowed ||
						!!identityBlock,
					disabledTitle:
						sourceUnavailableTitle ??
						(identityBlock
							? (identityBlock.reason ??
								t("common.accountSwitchAfterFirstMessage"))
							: credentialMutation.allowed
								? t("common.paneAccount")
								: standaloneMutationMessage),
					onSwitch: runAccountSwitch,
					onApplyNow: applyPendingAccountSwitch,
					onCancel: cancelPendingAccountSwitch,
					...(hostActions ? { hostActions } : {}),
					...(signInTarget ? { signInTarget } : {}),
					...(folderConflict ? { folderConflict } : {}),
					// Accounts added here never reach a remote backend's host.
					...(manageAccounts ? { onManageAccounts: manageAccounts } : {}),
				}
			: undefined,
		recoveryGroupAllows: accountChoices.recoveryGroupAllows,
		own: accountChoices,
		mustShow: !!pendingCredentialSwitch || !!accountFailure || accountMenuOpen,
		// The sign-in keeps its place beside the others: closing one of them
		// must not start it again.
		dialog: (
			<>
				{signIn.dialog}
				{sharing ? (
			<AccountSharingDialog
				provider={agent.provider}
				target={nameOfAccount(sharing.accountId)}
				accounts={sharing.accounts}
				nameOf={nameOfAccount}
				busy={sharing.busy ?? false}
				failure={sharing.failure}
				onCancel={() => setSharing(undefined)}
				onConfirm={() => runAccountSwitch(sharing.accountId, sharing)}
			/>
		) : accountsOpen ? (
			<AccountsDialog
				recovery={accountRecovery}
				onClose={() => {
					setAccountsOpen(false);
					setAccountRecovery(undefined);
				}}
			/>
		) : null}
			</>
		),
	};
}

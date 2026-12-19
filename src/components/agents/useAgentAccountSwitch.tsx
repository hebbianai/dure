import { type ComponentProps, type ReactNode, useState } from "react";
import { AccountsDialog } from "@/components/agents/AccountsDialog";
import type { AgentCredentialSwitcher } from "@/components/agents/AgentCredentialSwitcher";
import { useAccountServersOffer } from "@/components/agents/useAccountServersOffer";
import { useAgentAccountChoices } from "@/components/agents/useAgentAccountChoices";
import { useRuntimeOwnedValue } from "@/components/agents/useRuntimeOwnedValue";
import { useNativeAgentToolbarState } from "@/components/panels/useAgentPanelState";
import { noteSwitchByHand } from "@/lib/agents/accountServersLeft";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import { evaluateAgentProviderMutation } from "@/lib/agents/agentProviderMutationPolicy";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import {
	type CredentialProfileRecovery,
	runCredentialSwitchWithFeedback,
} from "@/lib/agents/credentialSwitchRecovery";
import {
	managedCredentialSwitchFailureMessage,
	managedCredentialSwitchIdentityBlock,
} from "@/lib/agents/freshCredentialSwitch";
import {
	supportsAccounts,
	supportsStructuredChat,
} from "@/lib/agents/providers";
import { t } from "@/lib/i18n";
import type { TerminalPaneBindingV1 } from "@/lib/terminal/terminalBinding";
import type { AccountProfile, Agent } from "@/types";

/** Where a surface runs an Agent's credential moves. */
export interface AgentAccountPort {
	switch(accountId: string | null): Promise<unknown>;
	applyPending(): Promise<unknown>;
	cancelPending(): Promise<unknown>;
	/** The pane also opens the account menu from its sign-in recovery. */
	readonly menu?: { open: boolean; onOpenChange(open: boolean): void };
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
	/** A pending switch, a failure or an open menu keeps the control shown. */
	readonly mustShow: boolean;
	/** The accounts dialog the switcher opens, while it is open. */
	readonly dialog: ReactNode;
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
	const [accountFailure, setAccountFailure] =
		useRuntimeOwnedValue<string>(runtimeOwnerKey);
	const [remoteRecoveryAccount, setRemoteRecoveryAccount] =
		useRuntimeOwnedValue<AccountProfile>(runtimeOwnerKey);

	// Servers are offered for an agent whose accounts are on this computer.
	const servers = useAccountServersOffer({
		agentId: agent.id,
		provider: agent.provider,
		accounts: accountChoices.choices,
		currentId: agentCredentialReferenceId(agent) ?? null,
		enabled:
			supportsAccounts(agent.provider) &&
			!accountChoices.backend &&
			project?.kind === "local",
		open: accountMenuOpen,
	});

	const sourceUnavailable = sourceUnavailableTitle !== undefined;
	const backendManaged = binding?.runtime === "hmux_managed_v1";
	const structuredRuntimeActionsAvailable =
		backendManaged && supportsStructuredChat(agent.provider);
	const credentialMutation = evaluateAgentProviderMutation(
		binding,
		"credential",
	);
	const standaloneMutationMessage = t("common.standaloneProviderSwapBlocked");

	const effectiveAccountId = agentCredentialReferenceId(agent) ?? null;
	const currentAccount = accountChoices.current(effectiveAccountId);
	// A launch-selection-only intent keeps its credential; the launch pills
	// present it, not the account switcher.
	const pendingCredentialSwitch =
		backendManaged &&
		(!agent.pendingCredentialSwitch?.targetLaunchSelection ||
			agent.pendingCredentialSwitch.targetCredentialId !==
				agent.pendingCredentialSwitch.sourceCredentialId)
			? agent.pendingCredentialSwitch
			: undefined;
	const identityBlock =
		backendManaged && !structuredRuntimeActionsAvailable
			? managedCredentialSwitchIdentityBlock(agent, agentRuntimeState)
			: undefined;
	const openAccountRecovery = (recovery: CredentialProfileRecovery) => {
		setAccountFailure(undefined);
		setAccountRecovery(recovery);
		setAccountsOpen(true);
	};
	// Say why it was blocked: waiting for the first message and a conflict the
	// user must resolve are different states.
	const reportAccountFailure = (error: unknown) => {
		if (structuredRuntimeActionsAvailable) {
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
	const runAccountSwitch = (accountId: string | null) => {
		setAccountFailure(undefined);
		setRemoteRecoveryAccount(undefined);
		// A login on a remote backend has no folder here: nothing to repair
		// or sign in on this computer's side.
		const localTarget = accountChoices.localAccount(accountId);
		void runCredentialSwitchWithFeedback({
			execute: async () => {
				// Only a managed Host can replace the running provider process.
				if (!credentialMutation.allowed || !backendManaged) {
					throw new Error(standaloneMutationMessage);
				}
				if (accountId && !accountChoices.choiceOf(accountId)) {
					throw new Error("credential_reference_unavailable");
				}
				await whileTransitioning(() =>
					servers.switchTo(accountId, () => port.switch(accountId)),
				);
			},
			account: localTarget,
			onRecovery: (recovery) => {
				setRemoteRecoveryAccount(localTarget);
				openAccountRecovery(recovery);
			},
			onFailure: (error) => {
				setRemoteRecoveryAccount(localTarget);
				reportAccountFailure(error);
			},
		}).then((outcome) => {
			if (outcome === "completed") setRemoteRecoveryAccount(undefined);
		});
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
		noteSwitchByHand(agent.id);
		void port.cancelPending().catch(reportAccountFailure);
	};
	const { backend } = accountChoices;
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

	return {
		switcher: supportsAccounts(agent.provider)
			? {
					agentId: agent.id,
					provider: agent.provider,
					open: menu.open,
					onOpenChange: menu.onOpenChange,
					accounts: accountChoices.choices,
					currentAccount,
					accountsLoading: !!backend?.loading,
					...(backend?.failed ? { accountsFailure: backend } : {}),
					accountsChecking: !!backend?.observing,
					addLogin: backend?.addLoginCommand,
					...(servers.offer ? { servers: servers.offer } : {}),
					followsGlobal: false,
					pending: pendingCredentialSwitch,
					failure: accountFailure,
					hostName: port.remote?.hostName ?? backend?.profileId,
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
					// Accounts added here never reach a remote backend's host.
					...(backend
						? {}
						: {
								onManageAccounts: () => {
									setAccountRecovery(undefined);
									setAccountsOpen(true);
								},
							}),
				}
			: undefined,
		mustShow: !!pendingCredentialSwitch || !!accountFailure || accountMenuOpen,
		dialog: accountsOpen ? (
			<AccountsDialog
				recovery={accountRecovery}
				onClose={() => {
					setAccountsOpen(false);
					setAccountRecovery(undefined);
				}}
			/>
		) : null,
	};
}

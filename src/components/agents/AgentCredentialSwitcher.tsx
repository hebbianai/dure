import {
	ChevronDown,
	Clock3,
	KeyRound,
	LogIn,
	Plus,
	Upload,
	UserCog,
	X,
	Zap,
} from "lucide-react";
import { useState } from "react";
import { AccountServersMenu } from "@/components/agents/AccountServersMenu";
import { CredentialAccountMenu } from "@/components/agents/CredentialAccountMenu";
import { RecoveryPinMenuItem } from "@/components/agents/RecoveryPinMenuItem";
import { SwitchNowLeaves } from "@/components/agents/SwitchNowLeaves";
import type { BackendSignInActions } from "@/components/agents/useBackendSignIn";
import type { AccountServersOffer } from "@/components/agents/useAccountServersOffer";
import {
	DropdownMenuItem,
	DropdownMenuLabel,
	DropdownMenuSeparator,
} from "@/components/ui/dropdown-menu";
import { Button } from "@/components/ui/button";
import { DureLoader } from "@/components/ui/dure-loader";
import { ToolbarControl } from "@/components/ui/toolbar-control";
import {
	type CredentialSwitcherLabel,
	credentialSwitcherLabel,
} from "@/lib/agents/credentialSwitcherLabel";
import {
	isOccupiedFolderFailure,
	isSwitchNotFailed,
	isSwitchReplaceable,
	isSwitchUnderWay,
	missingLoginFailure,
	targetSignedOutFailure,
} from "@/lib/agents/accountSwitchFailure";
import { accountChoiceName } from "@/lib/agents/agentAccountChoices";
import type { BackgroundWorkSession } from "@/lib/agents/chat/backgroundWork";
import type { PendingAccountSwitch } from "@/lib/agents/agentRuntimeAtRest";
import { recoveryMovesAccounts } from "@/lib/agents/providers";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import { t } from "@/lib/i18n";
import { useManagedCredentialSwitchTransition } from "@/lib/sessions/managed/managedCredentialSwitchTransition";
import { cn } from "@/lib/utils";
import { type AccountProfile, PROVIDERS, type Provider } from "@/types";

interface AgentCredentialSwitcherProps {
	agentId?: string;
	/** The agent's own session on this computer, whose background work the
	 * menu names where a waiting switch can be made now. */
	workSession?: BackgroundWorkSession | null;
	model?: string | null;
	provider: Provider;
	accounts: readonly AccountChoice[];
	currentAccount?: AccountChoice;
	/** A remote backend's logins are still being read, could not be, or are
	 * being observed on its host. */
	accountsLoading?: boolean;
	accountsFailure?: { retry(): void };
	accountsChecking?: boolean;
	/** Signing accounts in on the remote backend (`hostName`). */
	signIn?: BackendSignInActions;
	followsGlobal: boolean;
	pending?: PendingAccountSwitch;
	failure?: string;
	/** The account a switch the backend already admitted waits to start on,
	 * marked in the list while `failure` says that switch is under way
	 * (#2662). */
	waitingAccountId?: string | null;
	/** Whether choosing the account the agent still runs on, while that
	 * switch is under way, keeps it and ends the switch (#3836); false when
	 * the agent's backend needs an update for that, unset when not known. */
	waitingKeepsCurrent?: boolean;
	hostName?: string;
	accountBusy: boolean;
	/** Disables runtime mutations, not login or account management. */
	disabled: boolean;
	disabledTitle: string;
	/** Treat selecting the effective account as an explicit recovery action. */
	allowCurrentAccountReselect?: boolean;
	onSwitch: (accountId: string | null) => void;
	onApplyNow: () => void;
	onCancel: () => void;
	/** Signing in and copying on an SSH Host the app drives, for `account`:
	 * this computer's account a failed switch was moving to, else the current
	 * one. Absent on a remote backend, whose logins stay on its host. */
	hostActions?: {
		account: AccountProfile;
		login(account: AccountProfile): void;
		copy(account: AccountProfile): void;
	};
	/** The servers of the account's own that a switch leaves there. */
	servers?: AccountServersOffer;
	/** Adds an account to this computer; absent where those aren't offered. */
	onManageAccounts?: () => void;
	/** The account on this computer a failed switch was moving to, and its
	 * sign-in, offered beside a failure that found it signed out (#2662). */
	signInTarget?: { name: string; signIn: () => void };
	/** Recovery actions offered beside an occupied-folder conflict (#3530):
	 * switch to the next account with room and/or sign in separately. */
	folderConflict?: {
		switchAlternative?: { id: string; name: string };
		addAccount?: () => void;
	};
	/** Lets the owning pane open the menu, e.g. from a sign-in recovery. */
	open?: boolean;
	onOpenChange?: (open: boolean) => void;
	/** `toolbar` (default) draws the compact pane-toolbar control with a key
	 * mark; `value` reads like an About detail row value with a trailing chevron. */
	variant?: "toolbar" | "value";
	/** A direct offer while the agent is still on the named account. */
	suggestion?: { from: string | null; id: string; name: string };
}

export function AgentCredentialSwitcher({
	agentId,
	workSession,
	model,
	provider,
	accounts,
	currentAccount,
	accountsLoading = false,
	accountsFailure,
	accountsChecking = false,
	signIn,
	followsGlobal,
	pending,
	failure: reportedFailure,
	waitingAccountId,
	waitingKeepsCurrent,
	hostName,
	accountBusy,
	disabled,
	disabledTitle,
	allowCurrentAccountReselect = false,
	onSwitch,
	onApplyNow,
	onCancel,
	hostActions,
	servers,
	onManageAccounts,
	signInTarget,
	folderConflict,
	open: controlledOpen,
	onOpenChange,
	variant = "toolbar",
	suggestion,
}: AgentCredentialSwitcherProps) {
	const [ownOpen, setOwnOpen] = useState(false);
	const open = controlledOpen ?? ownOpen;
	const setOpen = onOpenChange ?? setOwnOpen;
	const replacing = useManagedCredentialSwitchTransition(agentId);
	const switching = accountBusy || replacing;
	const mutationDisabled = disabled || switching;
	const selectedAccountId = currentAccount?.id ?? null;
	// A switch under way that has since finished on the account it waited
	// for has nothing more to say.
	const settled =
		isSwitchUnderWay(reportedFailure) && waitingAccountId === selectedAccountId
			? undefined
			: reportedFailure;
	// A login whose folder is missing, or whose account isn't added, is fixed
	// in the accounts, which the menu then offers under the failure in place
	// of trying again (#2662).
	const missingLogin = onManageAccounts && missingLoginFailure(settled);
	// A switch kept because its account is signed out offers that account's
	// sign-in under the failure (#2662).
	const signedOut =
		signInTarget && targetSignedOutFailure(settled, signInTarget.name);
	const occupiedFolder =
		folderConflict &&
		(folderConflict.switchAlternative || folderConflict.addAccount) &&
		isOccupiedFolderFailure(settled);
	const failure = missingLogin || signedOut || settled;
	const named = (account: AccountChoice) => ({
		id: account.id,
		name: accountChoiceName(account).name,
		dir: account.dir,
	});
	// The account the agent still runs on ends a switch under way at its
	// first stage, on a backend that keeps it (#3836). Only an account the
	// menu lists: a login it doesn't list has no row to pick.
	const finishing = isSwitchUnderWay(failure) && !isSwitchReplaceable(failure);
	const staysOn =
		waitingKeepsCurrent !== undefined &&
		isSwitchReplaceable(failure) &&
		currentAccount &&
		accounts.some(({ id }) => id === currentAccount.id)
			? {
					account: named(currentAccount).name,
					...(!waitingKeepsCurrent && { outdated: true as const }),
				}
			: undefined;
	const switchAccount = (accountId: string | null) => {
		if (
			accountId === selectedAccountId &&
			!allowCurrentAccountReselect &&
			!(staysOn && !staysOn.outdated)
		)
			return;
		onSwitch(accountId);
	};
	const label = credentialSwitcherLabel({
		switching,
		failure,
		pending,
		accounts: accounts.map(named),
		currentAccount: currentAccount && named(currentAccount),
		restingDescription: disabled ? t("common.paneAccount") : disabledTitle,
		...(staysOn !== undefined && { staysOn }),
	});

	if (suggestion && !pending && !failure) {
		if (selectedAccountId !== suggestion.from || selectedAccountId === suggestion.id ||
			!accounts.some((account) => account.id === suggestion.id)) return null;
		return (
			<Button
				variant="outline"
				size="xs"
				wrap
				className="text-foreground"
				disabled={mutationDisabled}
				title={mutationDisabled ? label.description : undefined}
				onClick={() => switchAccount(suggestion.id)}
			>
				{switching ? label.status : t("work.new.switchAccount", { account: suggestion.name })}
			</Button>
		);
	}

	return (
		<CredentialAccountMenu
			open={open}
			onOpenChange={setOpen}
			provider={provider}
			model={model ?? null}
			accounts={accounts}
			currentAccountId={selectedAccountId}
			pendingAccountId={
				pending
					? pending.targetCredentialId
					: isSwitchUnderWay(failure)
						? waitingAccountId
						: undefined
			}
			followsGlobal={followsGlobal}
			hostName={hostName}
			// Past its first stage a switch can't be replaced or ended by a
			// pick, so none is offered (#2662).
			disabled={mutationDisabled || finishing}
			disabledTitle={
				switching || finishing
					? label.description
					: disabled
						? disabledTitle
						: undefined
			}
			loading={accountsLoading}
			checking={accountsChecking}
			loadFailure={
				accountsFailure && {
					message: t("agents.account.hostLoginsFailed", {
						host: hostName ?? "",
					}),
					retry: accountsFailure.retry,
				}
			}
			signInAgain={signIn?.again}
			onSwitch={switchAccount}
			onManageAccounts={onManageAccounts ?? signIn?.add}
			header={
				label.state !== "ready" ? (
					<>
						<DropdownMenuLabel className="whitespace-normal text-xs text-muted-foreground">
							{label.header}
						</DropdownMenuLabel>
						{missingLogin && (
							<>
								<DropdownMenuItem onSelect={onManageAccounts}>
									<UserCog />
									<span className="text-xs">
										{t("agents.chat.recovery.manageAccounts")}
									</span>
								</DropdownMenuItem>
								<DropdownMenuSeparator />
							</>
						)}
						{signedOut && (
							<>
								<DropdownMenuItem onSelect={signInTarget?.signIn}>
									<LogIn />
									<span className="text-xs">
										{t("agents.chat.recovery.signInTo", {
											account: signInTarget?.name ?? "",
										})}
									</span>
								</DropdownMenuItem>
								<DropdownMenuSeparator />
							</>
						)}
						{occupiedFolder && (
							<>
								{folderConflict.switchAlternative && (
									<DropdownMenuItem
										disabled={mutationDisabled}
										onSelect={() =>
											switchAccount(folderConflict.switchAlternative!.id)
										}
									>
										<KeyRound />
										<span className="text-xs">
											{t("work.new.switchAccount", {
												account: folderConflict.switchAlternative.name,
											})}
										</span>
									</DropdownMenuItem>
								)}
								{folderConflict.addAccount && (
									<DropdownMenuItem onSelect={folderConflict.addAccount}>
										<Plus />
										<span className="text-xs">
											{t("agents.account.signInSeparately")}
										</span>
									</DropdownMenuItem>
								)}
								<DropdownMenuSeparator />
							</>
						)}
					</>
				) : (
					// Why the accounts below can't be chosen, before anyone tries.
					disabled &&
					disabledTitle && (
						<DropdownMenuLabel className="whitespace-normal text-xs text-muted-foreground">
							{disabledTitle}
						</DropdownMenuLabel>
					)
				)
			}
			trigger={
				variant === "value" ? (
					<button
						type="button"
						aria-label={label.description}
						aria-busy={switching}
						data-credential-state={label.state}
						className={cn(
							"inline-flex max-w-full min-w-0 cursor-pointer items-center gap-1 rounded-sm text-xs transition-colors outline-none hover:opacity-80 focus-visible:ring-2 focus-visible:ring-ring/50",
							label.state === "error"
								? "text-destructive"
								: label.scheduled || label.state === "unconfirmed"
									? "text-status-warn"
									: "text-foreground",
						)}
					>
						{switching && <DureLoader size={12} decorative />}
						<span className="truncate">
							{label.status ?? label.account ?? t("common.default")}
						</span>
						<ChevronDown
							aria-hidden="true"
							className="size-3 shrink-0 text-muted-foreground"
						/>
					</button>
				) : (
					<ToolbarControl
						label={label.description}
						aria-busy={switching}
						reveal={3}
						className="max-w-[150px]"
						status={
							label.status && (
								<span role="status" aria-live="polite">
									{label.status}
								</span>
							)
						}
						data-credential-state={label.state}
						icon={<CredentialSwitchMark label={label} />}
					>
						{label.account === undefined ? undefined : (
							<span className="truncate">{label.account}</span>
						)}
					</ToolbarControl>
				)
			}
		>
			{servers && <AccountServersMenu offer={servers} />}
			{agentId && recoveryMovesAccounts(provider) && (
				<RecoveryPinMenuItem agentId={agentId} open={open} />
			)}
			{pending && (
				<>
					<DropdownMenuSeparator />
					{pending.lastError && !isSwitchNotFailed(pending.lastError) && (
						<DropdownMenuLabel className="text-[10px] text-destructive">
							{t("agents.account.switchFailedReselect")}
						</DropdownMenuLabel>
					)}
					<DropdownMenuItem
						className="items-start"
						disabled={mutationDisabled}
						onSelect={onApplyNow}
					>
						<span className="flex h-[1lh] shrink-0 items-center text-xs">
							<Zap />
						</span>
						<span className="flex min-w-0 flex-col">
							<span className="text-xs">
								{t("agents.account.interruptAndSwitchNow")}
							</span>
							{workSession && <SwitchNowLeaves session={workSession} />}
						</span>
					</DropdownMenuItem>
					<DropdownMenuItem disabled={mutationDisabled} onSelect={onCancel}>
						<X />
						<span className="text-xs">
							{t("agents.account.cancelScheduledSwitch")}
						</span>
					</DropdownMenuItem>
				</>
			)}
			{hostActions && (
				<>
					<DropdownMenuSeparator />
					<DropdownMenuItem
						disabled={switching}
						onSelect={() => hostActions.login(hostActions.account)}
					>
						<LogIn />
						<span className="text-xs">{t("agents.account.loginOnHost")}</span>
					</DropdownMenuItem>
					{PROVIDERS[provider].credentialFiles.length > 0 && (
						<DropdownMenuItem
							className="items-start"
							disabled={mutationDisabled}
							onSelect={() => hostActions.copy(hostActions.account)}
						>
							<span className="flex h-[1lh] shrink-0 items-center text-xs">
								<Upload />
							</span>
							<span className="flex min-w-0 flex-col whitespace-normal">
								<span className="text-xs">
									{t("agents.account.copyLocalToHost")}
								</span>
								<span className="text-meta text-muted-foreground">
									{t("agents.serverSignIn.shared")}
								</span>
							</span>
						</DropdownMenuItem>
					)}
				</>
			)}
		</CredentialAccountMenu>
	);
}

/** The leading glyph: a key at rest, a clock while a switch waits. */
function CredentialSwitchMark({ label }: { label: CredentialSwitcherLabel }) {
	if (label.state === "switching") return <DureLoader size={14} decorative />;
	const Mark = label.scheduled ? Clock3 : KeyRound;
	return (
		<Mark
			className={cn(
				"size-3.5 shrink-0",
				label.state === "error"
					? "text-destructive"
					: (label.scheduled || label.state === "unconfirmed") &&
							"text-status-warn",
			)}
		/>
	);
}

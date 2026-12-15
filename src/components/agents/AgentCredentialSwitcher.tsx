import { Clock3, KeyRound, LogIn, Upload, X, Zap } from "lucide-react";
import { useState } from "react";
import { CredentialAccountMenu } from "@/components/agents/CredentialAccountMenu";
import { RecoveryPinMenuItem } from "@/components/agents/RecoveryPinMenuItem";
import {
	DropdownMenuItem,
	DropdownMenuLabel,
	DropdownMenuSeparator,
} from "@/components/ui/dropdown-menu";
import { DureLoader } from "@/components/ui/dure-loader";
import { ToolbarControl } from "@/components/ui/toolbar-control";
import {
	type CredentialSwitcherLabel,
	credentialSwitcherLabel,
} from "@/lib/agents/credentialSwitcherLabel";
import { t } from "@/lib/i18n";
import { useManagedCredentialSwitchTransition } from "@/lib/sessions/managed/managedCredentialSwitchTransition";
import { cn } from "@/lib/utils";
import {
	type AccountProfile,
	type DeferredCredentialSwitchIntentV1,
	PROVIDERS,
	type Provider,
} from "@/types";

interface AgentCredentialSwitcherProps {
	agentId?: string;
	provider: Provider;
	accounts: readonly AccountProfile[];
	currentAccount?: AccountProfile;
	/** The account whose failed SSH switch needs explicit Login/Copy actions. */
	recoveryAccount?: AccountProfile;
	followsGlobal: boolean;
	pending?: DeferredCredentialSwitchIntentV1;
	failure?: string;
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
	onRemoteLogin: (account: AccountProfile) => void;
	onCopyToHost: (account: AccountProfile) => void;
	onManageAccounts: () => void;
	/** Lets the owning pane open the menu, e.g. from a sign-in recovery. */
	open?: boolean;
	onOpenChange?: (open: boolean) => void;
}

export function AgentCredentialSwitcher({
	agentId,
	provider,
	accounts,
	currentAccount,
	recoveryAccount,
	followsGlobal,
	pending,
	failure,
	hostName,
	accountBusy,
	disabled,
	disabledTitle,
	allowCurrentAccountReselect = false,
	onSwitch,
	onApplyNow,
	onCancel,
	onRemoteLogin,
	onCopyToHost,
	onManageAccounts,
	open: controlledOpen,
	onOpenChange,
}: AgentCredentialSwitcherProps) {
	const [ownOpen, setOwnOpen] = useState(false);
	const open = controlledOpen ?? ownOpen;
	const setOpen = onOpenChange ?? setOwnOpen;
	const replacing = useManagedCredentialSwitchTransition(agentId);
	const switching = accountBusy || replacing;
	const mutationDisabled = disabled || switching;
	const selectedAccountId = currentAccount?.id ?? null;
	const remoteActionAccount = recoveryAccount ?? currentAccount;
	const switchAccount = (accountId: string | null) => {
		if (accountId === selectedAccountId && !allowCurrentAccountReselect) return;
		onSwitch(accountId);
	};
	const label = credentialSwitcherLabel({
		switching,
		failure,
		pending,
		accounts,
		currentAccount,
		restingDescription: disabled ? t("common.paneAccount") : disabledTitle,
	});

	return (
		<CredentialAccountMenu
			open={open}
			onOpenChange={setOpen}
			provider={provider}
			accounts={accounts}
			currentAccountId={selectedAccountId}
			pendingAccountId={pending?.targetCredentialId}
			followsGlobal={followsGlobal}
			hostName={hostName}
			disabled={mutationDisabled}
			disabledTitle={
				switching ? label.description : disabled ? disabledTitle : undefined
			}
			onSwitch={switchAccount}
			onManageAccounts={onManageAccounts}
			header={
				label.state !== "ready" ? (
					<DropdownMenuLabel className="whitespace-normal text-xs text-muted-foreground">
						{label.description}
					</DropdownMenuLabel>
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
			}
		>
			{agentId && <RecoveryPinMenuItem agentId={agentId} open={open} />}
			{pending && (
				<>
					<DropdownMenuSeparator />
					{pending.lastError && (
						<DropdownMenuLabel className="text-[10px] text-destructive">
							{t("agents.account.switchFailedReselect")}
						</DropdownMenuLabel>
					)}
					<DropdownMenuItem disabled={mutationDisabled} onSelect={onApplyNow}>
						<Zap />
						<span className="text-xs">
							{t("agents.account.interruptAndSwitchNow")}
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
			{hostName && remoteActionAccount && (
				<>
					<DropdownMenuSeparator />
					<DropdownMenuItem
						disabled={switching}
						onSelect={() => onRemoteLogin(remoteActionAccount)}
					>
						<LogIn />
						<span className="text-xs">{t("agents.account.loginOnHost")}</span>
					</DropdownMenuItem>
					{PROVIDERS[provider].credentialFiles.length > 0 && (
						<DropdownMenuItem
							disabled={mutationDisabled}
							onSelect={() => onCopyToHost(remoteActionAccount)}
						>
							<Upload />
							<span className="text-xs">
								{t("agents.account.copyLocalToHost")}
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
					: label.scheduled && "text-status-warn",
			)}
		/>
	);
}

import { Check, Clock3, LogIn, Plus, RotateCw } from "lucide-react";
import { Fragment, type ReactElement, type ReactNode } from "react";
import { KeepWhole } from "@/components/common/KeepWhole";
import { LoadingRow } from "@/components/common/StatusBlocks";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuLabel,
	DropdownMenuSeparator,
	DropdownMenuTrigger,
	DropdownMenuSub,
	DropdownMenuSubTrigger,
	DropdownMenuSubContent,
} from "@/components/ui/dropdown-menu";
import { type AccountRow, AccountRowLabel, useAccountRowLimit } from "@/components/agents/AccountRowLabel";
import { accountChoiceName } from "@/lib/agents/agentAccountChoices";
import { useRegisteredAccountSync } from "@/lib/agents/registeredAccountSync";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import { t } from "@/lib/i18n";
import { PROVIDERS, type Provider } from "@/types";

/** One account menu for pane and shared conversations. Runtime changes remain
 * with the caller. A row a remote backend observed shows that reading, and
 * always a status line; with `localUsage`, every row's usage comes from this
 * computer's collector, and a reading only says whether its login is signed
 * out. `signInAgain` answers with the sign-in of a row that is signed out
 * where it lives, offered right under it. */
export function CredentialAccountMenu({
	submenu = false,
	embedded = false,
	open,
	onOpenChange,
	trigger,
	provider,
	model,
	accounts,
	currentAccountId,
	pendingAccountId,
	followsGlobal = false,
	hostName,
	localUsage = !hostName,
	disabled,
	disabledTitle,
	loading = false,
	checking = false,
	loadFailure,
	signInAgain,
	header,
	children,
	onSwitch,
	switchUnavailable,
	onManageAccounts,
}: {
	submenu?: boolean;
	embedded?: boolean;
	open: boolean;
	onOpenChange(open: boolean): void;
	trigger?: ReactElement;
	provider: Provider;
	/** Undefined for a new launch, null when the agent has no selected model. */
	model?: string | null;
	accounts: readonly AccountChoice[];
	currentAccountId: string | null | undefined;
	pendingAccountId?: string | null;
	followsGlobal?: boolean;
	hostName?: string;
	localUsage?: boolean;
	disabled: boolean;
	disabledTitle?: string;
	loading?: boolean;
	/** The rows' backend is observing its logins. */
	checking?: boolean;
	/** The rows could not be read; the menu offers to read them again. */
	loadFailure?: { message: string; retry(): void };
	signInAgain?(account: AccountChoice): (() => void) | undefined;
	header?: ReactNode;
	children?: ReactNode;
	onSwitch(id: string | null): void;
	switchUnavailable?(id: string): string | undefined;
	onManageAccounts?: () => void;
}) {
	const limitOf = useAccountRowLimit(provider, { open, localUsage });
	// Opening the menu lists the logins registered from the CLI too; the
	// caller's `accounts` follow the app's account list.
	useRegisteredAccountSync(open && localUsage);
	const choices: AccountRow[] = [
		{ id: null, name: t("agents.account.defaultCli") },
		...accounts,
	];
	const settled = !loading && !loadFailure;
	const Menu = submenu ? DropdownMenuSub : DropdownMenu;
	const Trigger = submenu ? DropdownMenuSubTrigger : DropdownMenuTrigger;
	const Content = submenu ? DropdownMenuSubContent : DropdownMenuContent;
	const rows = (
		<>
				{loadFailure && (
					<>
						<DropdownMenuLabel className="whitespace-normal text-xs text-destructive">
							<KeepWhole text={loadFailure.message} name={hostName} />
						</DropdownMenuLabel>
						<DropdownMenuItem
							onSelect={(event) => {
								event.preventDefault();
								loadFailure.retry();
							}}
						>
							<RotateCw />
							<span className="text-xs">{t("common.retry")}</span>
						</DropdownMenuItem>
						<DropdownMenuSeparator />
					</>
				)}
				{header}
				<DropdownMenuLabel className="text-[10px] text-muted-foreground">
					{PROVIDERS[provider].label}
					{hostName ? ` · ${hostName}` : ""}
				</DropdownMenuLabel>
				{loading && (
					<DropdownMenuLabel>
						<LoadingRow />
					</DropdownMenuLabel>
				)}
				{choices.map((account) => {
					const named =
						account.id === null
							? { name: account.name }
							: accountChoiceName({ ...account, id: account.id });
					const unavailable = account.id === null ? undefined : switchUnavailable?.(account.id);
					const again =
						account.id !== null && settled
							? signInAgain?.({ ...account, id: account.id })
							: undefined;
					return (
						<Fragment key={account.id ?? "default"}>
							<DropdownMenuItem
								// The check and the tag sit on the account's name, however
								// many usage lines follow it.
								className="items-start"
								disabled={disabled || loading || !!loadFailure || !!unavailable}
								title={unavailable ?? disabledTitle}
								onSelect={() => onSwitch(account.id)}
							>
								<span className="flex h-4 w-3 shrink-0 items-center">
									{pendingAccountId === account.id ? (
										<Clock3 className="text-status-warn" />
									) : (
										currentAccountId === account.id && (
											<Check className="text-status-run" />
										)
									)}
								</span>
								<AccountRowLabel
									account={account}
									provider={provider}
									limit={limitOf(account, !embedded && currentAccountId === account.id ? undefined : model)}
									checking={checking}
									localUsage={localUsage}
								/>
								{followsGlobal && currentAccountId === account.id && (
									<span className="shrink-0 text-[10px] leading-4 text-muted-foreground">
										{t("agents.account.global")}
									</span>
								)}
							</DropdownMenuItem>
							{again && (
								<DropdownMenuItem
									// Under the account's name, past its check.
									className="pl-7"
									aria-label={t("agents.chat.recovery.signInTo", {
										account: named.name,
									})}
									onSelect={again}
								>
									<LogIn />
									<span className="text-xs">
										{t("agents.chat.recovery.signIn")}
									</span>
								</DropdownMenuItem>
							)}
						</Fragment>
					);
				})}
				{children}
				{onManageAccounts && (
					<>
						<DropdownMenuSeparator />
						<DropdownMenuItem onSelect={onManageAccounts}>
							<Plus />
							<span className="text-xs">{t("agents.account.add")}</span>
						</DropdownMenuItem>
					</>
				)}
		</>
	);
	if (embedded) return rows;
	return (
		<Menu open={open} onOpenChange={onOpenChange}>
			<Trigger asChild={!submenu}>{trigger}</Trigger>
			<Content
				{...(!submenu ? { align: "end" as const } : {})}
				className="w-64 max-w-(--radix-dropdown-menu-content-available-width)"
			>
				{rows}
			</Content>
		</Menu>
	);
}

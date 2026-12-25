import { Check, Clock3, LogIn, Plus, RotateCw } from "lucide-react";
import { Fragment, type ReactElement, type ReactNode } from "react";
import { CopyableCommand } from "@/components/common/CopyableCommand";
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
import {
	AccountMenuLabel,
	type AccountMenuLimit,
	accountMenuLimit,
	accountMenuLimitDescription,
} from "@/components/usage/AccountMenuLabel";
import { useAccountUsageReport } from "@/components/usage/useAccountUsageReport";
import { accountChoiceName } from "@/lib/agents/agentAccountChoices";
import { useRegisteredAccountSync } from "@/lib/agents/registeredAccountSync";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import { t } from "@/lib/i18n";
import {
	providerAccountMeter,
	registeredLoginMeter,
} from "@/lib/usage/accountUsageMeter";
import { PROVIDERS, type Provider } from "@/types";

/** A row, the provider's default login (`id` null) among them. */
type MenuRow = Omit<AccountChoice, "id"> & { id: string | null };

/** The status line of a login a backend observed, when its windows say
 * nothing: signed out, or nothing known yet. While the backend is still
 * observing (`checking`), a row it has not answered for says so. A row of
 * this computer (`localUsage`) takes only "signed out" from the reading
 * (#2658): its numbers are this computer's, and a login nobody could check
 * shows what was known. */
function loginStatus(
	row: MenuRow,
	limit: AccountMenuLimit | null,
	checking: boolean,
	localUsage: boolean,
): string | undefined {
	if (row.id === null) return undefined;
	if (row.reading?.signedIn === false) return t("agents.status.signedOut");
	if (row.reading && !localUsage)
		return accountMenuLimitDescription(limit) === ""
			? t("usage.account.notCheckedYet")
			: undefined;
	return checking ? t("common.checking") : undefined;
}

/** One account menu for pane and shared conversations. Runtime changes remain
 * with the caller. A row a remote backend observed shows that reading, and
 * always a status line; with `localUsage`, every row's usage comes from this
 * computer's collector, and a reading only says whether its login is signed
 * out. `addLogin` is the command that adds a login where the
 * rows' logins live: offered when there are none, and under them when every
 * one is signed out. `signInAgain` answers with the sign-in of a row that is
 * signed out where it lives, offered right under it. */
export function CredentialAccountMenu({
	submenu = false,
	open,
	onOpenChange,
	trigger,
	provider,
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
	addLogin,
	signInAgain,
	header,
	children,
	onSwitch,
	onManageAccounts,
}: {
	submenu?: boolean;
	open: boolean;
	onOpenChange(open: boolean): void;
	trigger: ReactElement;
	provider: Provider;
	accounts: readonly AccountChoice[];
	currentAccountId: string | null;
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
	addLogin?: string;
	signInAgain?(account: AccountChoice): (() => void) | undefined;
	header?: ReactNode;
	children?: ReactNode;
	onSwitch(id: string | null): void;
	onManageAccounts?: () => void;
}) {
	const usage = useAccountUsageReport(provider, open && localUsage);
	// Opening the menu lists the logins registered from the CLI too; the
	// caller's `accounts` follow the app's account list.
	useRegisteredAccountSync(open);
	const choices: MenuRow[] = [
		{ id: null, name: t("agents.account.defaultCli") },
		...accounts,
	];
	const limit = (account: MenuRow) => {
		const nowSec = Date.now() / 1000;
		return accountMenuLimit(
			account.reading && !localUsage
				? registeredLoginMeter(account.reading.usage, nowSec)
				: usage
					? providerAccountMeter(
							provider,
							usage,
							account.id ?? undefined,
							account.dir,
							nowSec,
						)
					: null,
			nowSec,
		);
	};
	const settled = !loading && !loadFailure;
	const addLoginLine =
		addLogin && hostName && settled
			? accounts.length === 0
				? "empty"
				: accounts.every((account) => account.reading?.signedIn === false)
					? "footer"
					: undefined
			: undefined;
	const Menu = submenu ? DropdownMenuSub : DropdownMenu;
	const Trigger = submenu ? DropdownMenuSubTrigger : DropdownMenuTrigger;
	const Content = submenu ? DropdownMenuSubContent : DropdownMenuContent;
	return (
		<Menu open={open} onOpenChange={onOpenChange}>
			<Trigger asChild={!submenu}>{trigger}</Trigger>
			<Content
				{...(!submenu ? { align: "end" as const } : {})}
				className="w-64 max-w-(--radix-dropdown-menu-content-available-width)"
			>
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
					const rowLimit = limit(account);
					const named =
						account.id === null
							? { name: account.name }
							: accountChoiceName({ ...account, id: account.id });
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
								disabled={disabled || loading || !!loadFailure}
								title={disabledTitle}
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
								<AccountMenuLabel
									label={named.name}
									secondary={named.id}
									limit={rowLimit}
									detail={loginStatus(account, rowLimit, checking, localUsage)}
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
				{addLogin && addLoginLine && (
					<>
						{addLoginLine === "footer" && <DropdownMenuSeparator />}
						<div
							className={
								addLoginLine === "empty"
									? "flex flex-col gap-1.5 px-2 py-1.5 text-xs text-muted-foreground"
									: "flex flex-col gap-1 px-2 py-1 text-meta text-muted-foreground"
							}
							data-selectable
						>
							<span className="whitespace-normal">
								<KeepWhole
									text={t("agents.account.addHostLogin", { host: hostName! })}
									name={hostName}
								/>
							</span>
							<CopyableCommand command={addLogin} wrap />
						</div>
					</>
				)}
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
			</Content>
		</Menu>
	);
}

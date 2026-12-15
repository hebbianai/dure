import { Check, Clock3, Plus } from "lucide-react";
import type { ReactElement, ReactNode } from "react";
import { LoadingRow } from "@/components/common/StatusBlocks";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuLabel,
	DropdownMenuSeparator,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
	AccountMenuLabel,
	accountMenuLimit,
} from "@/components/usage/AccountMenuLabel";
import { useAccountUsageReport } from "@/components/usage/useAccountUsageReport";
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

/** One account menu for pane and shared conversations. Runtime changes remain
 * with the caller. A row a backend observed shows that reading; any other
 * row's usage comes from this computer's collector, when `localUsage`. */
export function CredentialAccountMenu({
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
	header,
	children,
	onSwitch,
	onManageAccounts,
}: {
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
			account.reading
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
	return (
		<DropdownMenu open={open} onOpenChange={onOpenChange}>
			<DropdownMenuTrigger asChild>{trigger}</DropdownMenuTrigger>
			<DropdownMenuContent
				align="end"
				className="w-64 max-w-(--radix-dropdown-menu-content-available-width)"
			>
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
				{choices.map((account) => (
					<DropdownMenuItem
						key={account.id ?? "default"}
						// The check and the tag sit on the account's name, however
						// many usage lines follow it.
						className="items-start"
						disabled={disabled || loading}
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
							label={account.name}
							limit={limit(account)}
							detail={
								account.reading?.signedIn === false
									? t("agents.status.signedOut")
									: undefined
							}
						/>
						{followsGlobal && currentAccountId === account.id && (
							<span className="shrink-0 text-[10px] leading-4 text-muted-foreground">
								{t("agents.account.global")}
							</span>
						)}
					</DropdownMenuItem>
				))}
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
			</DropdownMenuContent>
		</DropdownMenu>
	);
}

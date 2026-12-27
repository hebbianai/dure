import { ChevronDown } from "lucide-react";
import { useSignInDialog } from "@/components/agents/useSignInDialog";
import { Button } from "@/components/ui/button";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuRadioGroup,
	DropdownMenuRadioItem,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Titled } from "@/components/ui/tooltip";
import { AccountMenuLabel } from "@/components/usage/AccountMenuLabel";
import { signInTitle } from "@/lib/agents/chat/chatSignIn";
import { useLoginIdentity } from "@/lib/agents/loginIdentity";
import { providerSignIn } from "@/lib/agents/providerSignIn";
import { t } from "@/lib/i18n";
import { OPAQUE_SURFACE_CLASS } from "@/lib/ui/menuSurface";
import {
	type AccountMenuLimit,
	accountMenuLimitDescription,
} from "@/lib/usage/accountMenuLimit";
import { cn } from "@/lib/utils";
import { useStore } from "@/store";
import { type AccountProfile, PROVIDERS, type Provider } from "@/types";

export interface UsagePopoverAccount {
	id: string | undefined;
	dir: string | undefined;
}

export type UsageAccountLimit = AccountMenuLimit;

interface AccountChoice extends UsagePopoverAccount {
	name: string;
	account: AccountProfile | undefined;
}

function AccountItem({
	provider,
	profile,
	limit,
	onSelect,
	onLogin,
}: {
	provider: Provider;
	profile: AccountChoice;
	limit: UsageAccountLimit | null;
	onSelect: () => void;
	onLogin: () => void;
}) {
	const identity = useLoginIdentity(provider, profile.dir);
	const loggedOut = identity?.status === "unauthenticated";
	const label = identity?.email ?? profile.name;
	const usageDescription = accountMenuLimitDescription(limit);
	const content = (
		<AccountMenuLabel
			label={label}
			limit={loggedOut ? null : limit}
			detail={loggedOut ? t("common.login") : undefined}
		/>
	);
	if (loggedOut)
		return (
			<DropdownMenuItem
				aria-label={signInTitle(provider, profile.name)}
				data-slot={`${provider}-subscription-usage`}
				onSelect={onLogin}
				className="pl-6"
			>
				{content}
			</DropdownMenuItem>
		);
	return (
		<DropdownMenuRadioItem
			value={profile.id ? `credential:${profile.id}` : "default"}
			aria-label={`${PROVIDERS[provider].label} ${label}`}
			aria-description={usageDescription || undefined}
			data-slot={`${provider}-subscription-usage`}
			onSelect={onSelect}
			className="pl-6 pr-2 data-[state=checked]:bg-glass-menu-hover [&>[data-slot=dropdown-menu-radio-item-indicator]]:left-1.5 [&>[data-slot=dropdown-menu-radio-item-indicator]]:right-auto [&>[data-slot=dropdown-menu-radio-item-indicator]]:top-1.5"
		>
			{content}
		</DropdownMenuRadioItem>
	);
}

export function UsageAccountMenu({
	provider,
	title,
	activeLabel,
	accountLimit,
	menuBoundary,
}: {
	provider: Provider;
	title: string;
	activeLabel: string;
	accountLimit?: (profile: UsagePopoverAccount) => UsageAccountLimit | null;
	/** The area the menu stays inside, scrolling when its accounts do not
	 * fit; the window without one. */
	menuBoundary?: Element | null;
}) {
	const accounts = useStore((state) => state.accounts);
	const activeId = useStore((state) => state.activeAccounts[provider]);
	const setActiveAccount = useStore((state) => state.setActiveAccount);
	const profiles: AccountChoice[] = [
		{
			id: undefined,
			dir: undefined,
			name: t("agents.account.defaultCli"),
			account: undefined,
		},
		...accounts
			.filter((account) => account.provider === provider)
			.map((account) => ({
				id: account.id,
				dir: account.dir,
				name: account.name,
				account,
			})),
	];
	// Outlives the menu, which closes as a sign-in is chosen in it.
	const terminal = useSignInDialog();
	if (profiles.length === 1) {
		return (
			<div className="flex min-h-7 min-w-0 items-center px-2 text-xs">
				<Titled title={activeLabel}>
					<span className="whitespace-normal [overflow-wrap:anywhere]">{activeLabel}</span>
				</Titled>
			</div>
		);
	}
	return (
		<>
			<DropdownMenu>
				<DropdownMenuTrigger asChild>
					<Button
						type="button"
						variant="ghost"
						size="sm"
						aria-label={t("usage.account.switch", { provider: title })}
						className="h-auto min-h-7 w-full min-w-0 justify-between gap-2 px-2 font-normal transition-colors"
					>
						<Titled title={activeLabel}>
							<span className="min-w-0 whitespace-normal [overflow-wrap:anywhere]">{activeLabel}</span>
						</Titled>
						<ChevronDown
							aria-hidden="true"
							className="size-3 text-muted-foreground"
						/>
					</Button>
				</DropdownMenuTrigger>
				<DropdownMenuContent
					side="bottom"
					align="start"
					collisionPadding={8}
					collisionBoundary={menuBoundary ?? undefined}
					className={cn(
						OPAQUE_SURFACE_CLASS,
						"[&_[data-slot=account-menu-label]]:whitespace-normal [&_[data-slot=account-menu-label]]:[overflow-wrap:anywhere]",
						"w-(--radix-dropdown-menu-trigger-width) max-w-(--radix-dropdown-menu-content-available-width)",
					)}
				>
					<DropdownMenuRadioGroup
						value={activeId ? `credential:${activeId}` : "default"}
					>
						{profiles.map((profile) => (
							<AccountItem
								key={profile.id ?? "default"}
								provider={provider}
								profile={profile}
								limit={accountLimit?.(profile) ?? null}
								onSelect={() => setActiveAccount(provider, profile.id)}
								onLogin={() =>
									void terminal.open(
										providerSignIn(provider, profile.name, profile.account),
									)
								}
							/>
						))}
					</DropdownMenuRadioGroup>
				</DropdownMenuContent>
			</DropdownMenu>
			{terminal.dialog}
		</>
	);
}

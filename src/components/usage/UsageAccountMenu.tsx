import { ChevronDown, ChevronRight, Circle } from "lucide-react";
import { useMemo, useState } from "react";
import { useSignInDialog } from "@/components/agents/useSignInDialog";
import { Button } from "@/components/ui/button";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuLabel,
	DropdownMenuRadioGroup,
	DropdownMenuRadioItem,
	DropdownMenuSeparator,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Titled } from "@/components/ui/tooltip";
import { AccountMenuLabel } from "@/components/usage/AccountMenuLabel";
import { useKnownBackendLogins } from "@/lib/agents/backendLoginRegistry";
import { signInTitle } from "@/lib/agents/chat/chatSignIn";
import {
	loginIdentityKey,
	useLoginIdentities,
} from "@/lib/agents/loginIdentity";
import { providerSignIn } from "@/lib/agents/providerSignIn";
import { t } from "@/lib/i18n";
import type { AccountLoginIdentity } from "@/lib/ipc";
import { OPAQUE_SURFACE_CLASS } from "@/lib/ui/menuSurface";
import {
	type AccountMenuLimit,
	accountMenuLimitDescription,
} from "@/lib/usage/accountMenuLimit";
import {
	buildUsageAccountMenu,
	collectUsageAccountCandidates,
	resolveSelectedProviderAccount,
	type UsageAccountMenuRow,
} from "@/lib/usage/usageAccountMenuModel";
import { cn } from "@/lib/utils";
import { useStore } from "@/store";
import { PROVIDERS, type Provider } from "@/types";

export interface UsagePopoverAccount {
	id: string | undefined;
	dir: string | undefined;
}

export type UsageAccountLimit = AccountMenuLimit;

const rowAriaLabel = (provider: Provider, row: UsageAccountMenuRow) =>
	row.secondary
		? `${PROVIDERS[provider].label} ${row.label} · ${row.secondary}`
		: `${PROVIDERS[provider].label} ${row.label}`;

export function UsageAccountMenu({
	provider,
	title,
	activeLabel,
	activeIdentity,
	showScope = false,
	accountLimit,
	menuBoundary,
}: {
	provider: Provider;
	title: string;
	activeLabel: string;
	activeIdentity?: AccountLoginIdentity | null;
	showScope?: boolean;
	accountLimit?: (profile: UsagePopoverAccount) => UsageAccountLimit | null;
	/** The area the menu stays inside, scrolling when its accounts do not
	 * fit; the window without one. */
	menuBoundary?: Element | null;
}) {
	const accounts = useStore((state) => state.accounts);
	const activeId = useStore((state) => state.activeAccounts[provider]);
	const setActiveAccount = useStore((state) => state.setActiveAccount);
	const [menuOpen, setMenuOpen] = useState(false);
	const [showOtherSources, setShowOtherSources] = useState(false);

	const providerAccounts = useMemo(
		() => accounts.filter((account) => account.provider === provider),
		[accounts, provider],
	);
	const activeDir = resolveSelectedProviderAccount(accounts, provider, activeId)?.dir;
	const dirs = useMemo(
		() => [undefined, ...providerAccounts.map((account) => account.dir)],
		[providerAccounts],
	);
	const { identities, signedInAt } = useLoginIdentities(provider, dirs, menuOpen);
	const known = useKnownBackendLogins("local", provider);
	const systemLabel = t("agents.account.defaultCli");

	const model = useMemo(() => {
		const candidates = collectUsageAccountCandidates({
			provider,
			accounts: providerAccounts,
			systemLabel,
			identityFor: (dir) => {
				const cached = identities.get(loginIdentityKey(provider, dir));
				return cached !== undefined ? cached : dir === activeDir ? activeIdentity : undefined;
			},
			signedInAtFor: (dir) => signedInAt.get(loginIdentityKey(provider, dir)),
			registry: known?.registry,
			registryReadAtMs: known?.readAtMs,
		});
		return buildUsageAccountMenu({ candidates, activeId, systemLabel });
	}, [provider, providerAccounts, systemLabel, identities, signedInAt, activeDir, activeIdentity, known, activeId]);

	// Outlives the menu, which closes as a sign-in is chosen in it.
	const terminal = useSignInDialog();
	const triggerLabel = model.activeTrigger.label || activeLabel;
	const triggerSecondary = model.activeTrigger.secondary;
	const scopeLabel = showScope ? (
		<span data-slot="usage-account-scope-label" className="px-2 text-meta text-muted-foreground">
			{t("usage.account.selectedOnThisComputer")}
		</span>
	) : null;

	if (!model.hasChoices) {
		const soleSignedOut = showScope && model.signedOut.length === 1 ? model.signedOut[0] : undefined;
		if (soleSignedOut) {
			return (
				<div className="flex min-w-0 flex-col gap-0.5">
					{scopeLabel}
					<Button
						type="button"
						variant="ghost"
						size="sm"
						aria-label={signInTitle(provider, soleSignedOut.name)}
						data-slot={`${provider}-subscription-usage`}
						data-signed-out="true"
						onClick={() =>
							void terminal.open(
								providerSignIn(provider, soleSignedOut.name, soleSignedOut.account),
							)
						}
						className="h-auto min-h-7 w-full min-w-0 justify-start px-2 py-1 text-left font-normal transition-colors"
					>
						<AccountMenuLabel
							label={soleSignedOut.label}
							secondary={soleSignedOut.secondary}
							limit={null}
							detail={t("common.login")}
							detailTone="warn"
						/>
					</Button>
					{terminal.dialog}
				</div>
			);
		}
		return (
			<div className="flex min-w-0 flex-col gap-0.5">
				{scopeLabel}
				<div className="flex min-h-7 min-w-0 items-center px-2 text-xs">
					<Titled title={triggerLabel}>
						<span className="whitespace-normal [overflow-wrap:anywhere]">{triggerLabel}</span>
					</Titled>
				</div>
			</div>
		);
	}
	return (
		<div className="flex min-w-0 flex-col gap-0.5">
			{scopeLabel}
			<DropdownMenu
				onOpenChange={(open) => {
					setMenuOpen(open);
					if (!open) setShowOtherSources(false);
				}}
			>
				<DropdownMenuTrigger asChild>
					<Button
						type="button"
						variant="ghost"
						size="sm"
						aria-label={t("usage.account.switch", { provider: title })}
						className="h-auto min-h-7 w-full min-w-0 justify-between gap-2 px-2 py-1 font-normal transition-colors"
					>
						<span className="flex min-w-0 flex-wrap items-baseline gap-x-1.5 gap-y-0.5 text-left">
							<Titled title={triggerLabel}>
								<span className="min-w-0 whitespace-normal [overflow-wrap:anywhere]">{triggerLabel}</span>
							</Titled>
							{triggerSecondary && (
								<span
									data-slot="usage-account-trigger-secondary"
									className="min-w-0 max-w-full font-mono text-meta text-muted-foreground whitespace-normal [overflow-wrap:anywhere]"
								>
									{triggerSecondary}
								</span>
							)}
						</span>
						<ChevronDown aria-hidden="true" className="size-3 shrink-0 text-muted-foreground" />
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
						"[&_[data-slot=account-menu-secondary]]:whitespace-normal [&_[data-slot=account-menu-secondary]]:[overflow-wrap:anywhere]",
						"w-(--radix-dropdown-menu-trigger-width) max-w-(--radix-dropdown-menu-content-available-width)",
					)}
				>
					{showScope && (
						<>
							<DropdownMenuLabel
								data-slot="usage-account-scope-note"
								className="px-2 py-1.5 text-meta font-normal leading-snug whitespace-normal text-muted-foreground"
							>
								{t("usage.account.selectionScopeNote")}
							</DropdownMenuLabel>
							<DropdownMenuSeparator />
						</>
					)}
					{model.selectable.length > 0 && (
						<DropdownMenuRadioGroup value={model.radioValue}>
							{model.selectable.map((row) => {
								const limit = accountLimit?.(row) ?? null;
								return (
									<DropdownMenuRadioItem
										key={row.key}
										value={row.key}
										aria-label={rowAriaLabel(provider, row)}
										aria-description={accountMenuLimitDescription(limit) || undefined}
										data-slot={`${provider}-subscription-usage`}
										onSelect={() => setActiveAccount(provider, row.id)}
										className="pl-6 pr-2 data-[state=checked]:bg-glass-menu-hover [&>[data-slot=dropdown-menu-radio-item-indicator]]:left-1.5 [&>[data-slot=dropdown-menu-radio-item-indicator]]:right-auto [&>[data-slot=dropdown-menu-radio-item-indicator]]:top-1.5"
									>
										<AccountMenuLabel label={row.label} secondary={row.secondary} limit={limit} />
									</DropdownMenuRadioItem>
								);
							})}
						</DropdownMenuRadioGroup>
					)}
					{model.alternateSources.length > 0 && (
						<>
							{model.selectable.length > 0 && <DropdownMenuSeparator />}
							<DropdownMenuItem
								data-slot="usage-account-other-sources-toggle"
								aria-expanded={showOtherSources}
								onSelect={(event) => {
									event.preventDefault();
									setShowOtherSources((open) => !open);
								}}
								className="justify-between gap-2 px-2 py-1.5 text-meta text-muted-foreground"
							>
								<span>
									{model.alternateSources.length === 1
										? t("usage.account.otherSource")
										: t("usage.account.otherSources", { count: model.alternateSources.length })}
								</span>
								{showOtherSources ? (
									<ChevronDown aria-hidden="true" className="size-3 shrink-0" />
								) : (
									<ChevronRight aria-hidden="true" className="size-3 shrink-0" />
								)}
							</DropdownMenuItem>
							{showOtherSources &&
								model.alternateSources.map((row) => {
									const limit = accountLimit?.(row) ?? null;
									return (
										<DropdownMenuItem
											key={row.key}
											aria-label={rowAriaLabel(provider, row)}
											aria-description={accountMenuLimitDescription(limit) || undefined}
											data-slot={`${provider}-subscription-usage-alternate`}
											onSelect={() => setActiveAccount(provider, row.id)}
											className="pl-6 pr-2"
										>
											<AccountMenuLabel label={row.label} secondary={row.secondary} limit={limit} />
										</DropdownMenuItem>
									);
								})}
						</>
					)}
					{model.signedOut.length > 0 && (
						<>
							{(model.selectable.length > 0 || model.alternateSources.length > 0) && <DropdownMenuSeparator />}
							{model.signedOut.map((row) => (
								<DropdownMenuItem
									key={row.key}
									aria-label={signInTitle(provider, row.name)}
									data-slot={`${provider}-subscription-usage`}
									data-signed-out="true"
									onSelect={() => void terminal.open(providerSignIn(provider, row.name, row.account))}
									className="relative pl-6 pr-2"
								>
									{row.selected && (
										<span
											aria-hidden="true"
											className="pointer-events-none absolute left-1.5 top-1.5 flex size-3.5 items-center justify-center text-muted-foreground"
										>
											<Circle className="size-2! fill-current stroke-none" />
										</span>
									)}
									<AccountMenuLabel
										label={row.label}
										secondary={row.secondary}
										limit={null}
										detail={t("common.login")}
										detailTone="warn"
									/>
								</DropdownMenuItem>
							))}
						</>
					)}
				</DropdownMenuContent>
			</DropdownMenu>
			{terminal.dialog}
		</div>
	);
}

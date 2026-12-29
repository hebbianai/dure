import { ExternalLink, Plus, UserCog } from "lucide-react";
import { Popover } from "radix-ui";
import { useState } from "react";
import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import { RefreshButton } from "@/components/ui/refresh-button";
import { Titled } from "@/components/ui/tooltip";
import {
	type UsageAccountLimit,
	UsageAccountMenu,
	type UsagePopoverAccount,
} from "@/components/usage/UsageAccountMenu";
import {
	type CollectorInstall,
	CollectorInstallAction,
	ProviderUsageReadout,
	UsageActionRow,
	UsageDivider,
} from "@/components/usage/ProviderUsageReadout";
import { useOnShown } from "@/components/usage/useOnShown";
import { useLoginIdentity } from "@/lib/agents/loginIdentity";
import { supportsAccounts } from "@/lib/agents/providers";
import { keepsToSystemLogin } from "@/lib/agents/windowsLimits";
import { t } from "@/lib/i18n";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import type { ProviderUsageView } from "@/lib/usage/providerUsageView";
import { isUsageScope } from "@/lib/usage/usageScope";
import { useStore } from "@/store";
import type { Provider } from "@/types";

export type { UsagePopoverAccount } from "@/components/usage/UsageAccountMenu";

export interface UsageRefreshAction {
	busy: boolean;
	disabled: boolean;
	failed: boolean;
	/** The refresh showed the last check of this computer's backend, which
	 * checks these accounts and could not be asked to now; `checked` says
	 * whether it has checked them yet. The readings say when. */
	showedLast: { checked: boolean } | null;
	onRefresh: () => void;
	/** The popover opened and shows the readings: check them again when
	 * they are behind the account usage check's schedule. */
	onShown: () => void;
}

export function ProviderUsagePopoverContent({
	provider,
	title,
	view,
	accountLimit,
	install,
	refresh,
	onAddAccount,
}: {
	provider: Provider;
	title: string;
	view: ProviderUsageView;
	accountLimit?: (profile: UsagePopoverAccount) => UsageAccountLimit | null;
	/** How to install the collector, when the view offers it. */
	install?: CollectorInstall;
	refresh?: UsageRefreshAction;
	onAddAccount: () => void;
}) {
	const accounts = useStore((state) => state.accounts);
	const activeId = useStore((state) => state.activeAccounts[provider]);
	const active = accounts.find(
		(account) => account.provider === provider && account.id === activeId,
	);
	const identity = useLoginIdentity(provider, active?.dir);
	// The account menu stays above the card's actions and scrolls there.
	const [menuBoundary, setMenuBoundary] = useState<HTMLDivElement | null>(null);
	// The content mounts as the popover opens.
	useOnShown(refresh?.onShown, provider);
	return (
		<div data-slot="provider-usage-popover-content" data-provider={provider}>
			<div ref={setMenuBoundary}>
				<div
					data-slot="provider-usage-popover-header"
					className="flex min-h-usage-popover-header flex-col gap-0.5 pb-1"
				>
					<div className="flex min-h-6 min-w-0 items-center gap-2 px-2">
						<ProviderGlyph
							provider={provider}
							className="size-3.5 shrink-0 text-muted-foreground"
						/>
						<span className="min-w-0 flex-1 truncate text-xs font-medium">
							{title}
						</span>
						{identity?.plan && (
							<Titled title={identity.plan}>
								<span className="max-w-[40%] truncate text-meta text-muted-foreground">
									{identity.plan}
								</span>
							</Titled>
						)}
						{refresh && (
							<RefreshButton
								busy={refresh.busy}
								aria-busy={refresh.busy}
								disabled={refresh.disabled}
								onClick={refresh.onRefresh}
								className="shrink-0"
							/>
						)}
					</div>
					<UsageAccountMenu
						provider={provider}
						title={title}
						activeLabel={identity?.email ?? active?.name ?? t("agents.account.defaultCli")}
						accountLimit={accountLimit}
						menuBoundary={menuBoundary}
					/>
				</div>
				{refresh?.failed && (
					<p role="alert" className="px-2 py-1 text-xs text-destructive">
						{t("usage.source.refreshFailedKeepLast")}
					</p>
				)}
				{refresh?.showedLast && (
					<p role="status" className="px-2 py-1 text-xs text-muted-foreground">
						{t(
							refresh.showedLast.checked
								? "usage.source.backendShowsLastCheck"
								: "usage.source.backendNotCheckedYet",
						)}
					</p>
				)}
				<UsageDivider />
				<ProviderUsageReadout provider={provider} view={view} />
			</div>
			{/* Dure keeps no accounts of the other providers to add to or manage. */}
			{supportsAccounts(provider) && (
				<>
					<UsageDivider />
					{!keepsToSystemLogin(provider) && (
						<Popover.Close asChild>
							<UsageActionRow
								label={t("settings.accounts.add")}
								detail={
									<Plus
										aria-hidden="true"
										className="size-3 text-muted-foreground"
									/>
								}
								onClick={onAddAccount}
							/>
						</Popover.Close>
					)}
					{/* Renaming and removing live in Settings → Accounts alone, so the
					    popover needs no second copy of their confirmation. */}
					<Popover.Close asChild>
						<UsageActionRow
							label={t("usage.action.manageAccounts")}
							detail={
								<UserCog
									aria-hidden="true"
									className="size-3 text-muted-foreground"
								/>
							}
							onClick={() => openSettingsPage("accounts", { provider })}
						/>
					</Popover.Close>
				</>
			)}
			{/* Only where that page has something about this provider. */}
			{isUsageScope(provider) && (
				<Popover.Close asChild>
					<UsageActionRow
						label={t("usage.action.statsUsage")}
						detail={<ExternalLink className="size-3 text-muted-foreground" />}
						onClick={() => openSettingsPage("usage")}
					/>
				</Popover.Close>
			)}
			{view.offerCollectorInstall && install && (
				<CollectorInstallAction {...install} />
			)}
		</div>
	);
}

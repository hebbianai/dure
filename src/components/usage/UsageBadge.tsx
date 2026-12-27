// The title bar's usage rings: one for each provider with a login whose use
// Dure reads (usageProviders), each opening its own popover. The numbers are
// the active account's; usageAccounts says how far they can be told apart.
// The popover's usage readout is the same view Settings → Stats & Usage draws:
// lib/usage/providerUsageView builds it, usage/ProviderUsageReadout renders it.

import { message as messageDialog } from "@tauri-apps/plugin-dialog";
import { useRef, useState } from "react";
import { AccountsDialog } from "@/components/agents/AccountsDialog";
import { ProviderUsagePopover } from "@/components/usage/ProviderUsagePopover";
import { useRecentUsage } from "@/components/usage/useRecentUsage";
import { t } from "@/lib/i18n";
import { claudeCollectorInstall } from "@/lib/ipc";
import { usageProviders } from "@/lib/usage/accountUsageProfiles";
import { providerLastCheckAt } from "@/lib/usage/accountUsageSnapshots";
import type { UsageRefreshProvider } from "@/lib/usage/recentUsageClient";
import { useStore } from "@/store";

export function UsageBadge() {
	const hidden = useStore((s) => s.uiPrefs?.hiddenUsageProviders);
	const accounts = useStore((s) => s.accounts);
	const {
		u5,
		u24,
		collector,
		setCollector,
		refreshing,
		refreshError,
		showedLast,
		refresh,
		checkWhenBehind,
	} = useRecentUsage(accounts);
	const [installing, setInstalling] = useState(false);
	// The dialog outlives its ring, which goes with a provider's last account.
	const [addingAccount, setAddingAccount] =
		useState<UsageRefreshProvider | null>(null);
	const addingFrom = useRef<HTMLButtonElement | null>(null);

	const installCollector = () => {
		setInstalling(true);
		claudeCollectorInstall()
			.then((s) => setCollector(s))
			.catch((error) => {
				void messageDialog(String(error), {
					title: t("usage.collector.installFailed"),
					kind: "error",
				});
			})
			.finally(() => setInstalling(false));
	};

	if (!u5) return null;
	const reports = { u5, u24, collector, nowSec: Date.now() / 1000 };
	return (
		<div className="flex items-center gap-1">
			{usageProviders(accounts, u5)
				.filter((provider) => !hidden?.includes(provider))
				.map((provider) => (
					<ProviderUsagePopover
						key={provider}
						provider={provider}
						reports={reports}
						install={{ installing, onInstall: installCollector }}
						refresh={{
							busy: refreshing === provider,
							disabled: refreshing != null,
							failed: refreshError === provider,
							showedLast:
								showedLast === provider
									? { checked: providerLastCheckAt(u5, provider) !== null }
									: null,
							onRefresh: () => void refresh(provider),
							onShown: () => void checkWhenBehind([provider]),
						}}
						addingAccount={addingAccount !== null}
						onAddAccount={(ring) => {
							addingFrom.current = ring;
							setAddingAccount(provider);
						}}
					/>
				))}
			{addingAccount && (
				<AccountsDialog
					initialAddingProvider={addingAccount}
					returnFocusRef={addingFrom}
					onClose={() => setAddingAccount(null)}
				/>
			)}
		</div>
	);
}

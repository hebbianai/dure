import { useRef, useState } from "react";
import { AccountsDialog } from "@/components/agents/AccountsDialog";
import {
	type AccountMenuLimit,
	accountMenuLimit,
} from "@/components/usage/AccountMenuLabel";
import {
	ProviderUsagePopoverContent,
	type UsagePopoverAccount,
	type UsageRefreshAction,
} from "@/components/usage/ProviderUsagePopoverContent";
import type { CollectorInstall } from "@/components/usage/ProviderUsageReadout";
import { UsageMeterPopover } from "@/components/usage/UsageMeterPopover";
import {
	type ProviderUsageReports,
	useProviderUsageView,
} from "@/components/usage/useProviderUsageState";
import type { UsageRecentReport } from "@/lib/ipc";
import { providerAccountMeter } from "@/lib/usage/accountUsageMeter";
import { usageProviderName } from "@/lib/usage/accountUsageProfiles";
import { usageSurface } from "@/lib/usage/providerUsageView";
import type { UsageRefreshProvider } from "@/lib/usage/recentUsageClient";
import { limitReached } from "@/lib/usage/usageMeter";

/** One account's limits in the popover's account menu, with the credits it
 * has left where the provider reports them. */
function accountLimit(
	provider: UsageRefreshProvider,
	u5: UsageRecentReport,
	{ id, dir }: UsagePopoverAccount,
	nowSec: number,
): AccountMenuLimit | null {
	const { separateLimitName, credits } = usageSurface(provider);
	const meter = providerAccountMeter(provider, u5, id, dir, nowSec);
	const limit = accountMenuLimit(meter, nowSec, separateLimitName());
	if (!credits) return limit;
	return {
		pct: null,
		reset: null,
		...limit,
		credits: credits(u5, id, nowSec, limitReached(meter?.pct)),
	};
}

/** A provider's ring in the title bar and the popover it opens: the active
 * account's limits, and the accounts to switch to or add. */
export function ProviderUsagePopover({
	provider,
	reports,
	install,
	refresh,
}: {
	provider: UsageRefreshProvider;
	reports: ProviderUsageReports;
	install: CollectorInstall;
	refresh: UsageRefreshAction;
}) {
	const [addingAccount, setAddingAccount] = useState(false);
	const trigger = useRef<HTMLButtonElement>(null);
	const view = useProviderUsageView(provider, reports);
	return (
		<>
			<UsageMeterPopover
				provider={provider}
				triggerRef={trigger}
				restoreFocusOnClose={!addingAccount}
				pct={view.pct}
				tip={view.tip}
				dataSlot={`${provider}-usage-popover`}
			>
				<ProviderUsagePopoverContent
					provider={provider}
					title={usageProviderName(provider)}
					view={view}
					accountLimit={(profile) =>
						accountLimit(provider, reports.u5, profile, reports.nowSec)
					}
					install={install}
					refresh={refresh}
					onAddAccount={() => setAddingAccount(true)}
				/>
			</UsageMeterPopover>
			{addingAccount && (
				<AccountsDialog
					initialAddingProvider={provider}
					returnFocusRef={trigger}
					onClose={() => setAddingAccount(false)}
				/>
			)}
		</>
	);
}

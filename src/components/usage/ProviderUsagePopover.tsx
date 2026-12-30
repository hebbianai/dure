import { useRef } from "react";
import {
	ProviderUsagePopoverContent,
	type UsagePopoverAccount,
	type UsageRefreshAction,
} from "@/components/usage/ProviderUsagePopoverContent";
import type { CollectorInstall } from "@/components/usage/ProviderUsageReadout";
import { UsageMeterPopover } from "@/components/usage/UsageMeterPopover";
import {
	type ProviderUsageReports,
	useActiveAccount,
	useProviderUsageView,
} from "@/components/usage/useProviderUsageState";
import type { UsageRecentReport } from "@/lib/ipc";
import {
	type AccountMenuLimit,
	accountMenuLimit,
} from "@/lib/usage/accountMenuLimit";
import { providerAccountMeter } from "@/lib/usage/accountUsageMeter";
import { usageProviderName } from "@/lib/usage/accountUsageProfiles";
import { usageSurface } from "@/lib/usage/providerUsageView";
import type { UsageRefreshProvider } from "@/lib/usage/recentUsageClient";
import { usageHover } from "@/lib/usage/usageHover";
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
	const meter = providerAccountMeter(provider, u5, id, dir, nowSec, null);
	const limit = accountMenuLimit(meter, nowSec, separateLimitName());
	if (!credits) return limit;
	return {
		lines: [],
		...limit,
		credits: credits(u5, id, nowSec, limitReached(meter?.pct)),
	};
}

/** A provider's ring in the title bar and the popover it opens: the active
 * account's limits, and the accounts to switch to. `onAddAccount` gets the
 * ring, which takes the focus back after the dialog it opens. */
export function ProviderUsagePopover({
	provider,
	reports,
	install,
	refresh,
	addingAccount,
	onAddAccount,
}: {
	provider: UsageRefreshProvider;
	reports: ProviderUsageReports;
	install: CollectorInstall;
	refresh: UsageRefreshAction;
	addingAccount: boolean;
	onAddAccount: (ring: HTMLButtonElement | null) => void;
}) {
	const trigger = useRef<HTMLButtonElement>(null);
	const view = useProviderUsageView(provider, reports);
	const account = useActiveAccount(provider);
	const name = usageProviderName(provider);
	return (
		<UsageMeterPopover
			provider={provider}
			triggerRef={trigger}
			restoreFocusOnClose={!addingAccount}
			pct={view.pct}
			room={view.room}
			hover={usageHover(view, name, account?.name)}
			dataSlot={`${provider}-usage-popover`}
		>
			<ProviderUsagePopoverContent
				provider={provider}
				title={name}
				view={view}
				accountLimit={(profile) =>
					accountLimit(provider, reports.u5, profile, reports.nowSec)
				}
				install={install}
				refresh={refresh}
				onAddAccount={() => onAddAccount(trigger.current)}
			/>
		</UsageMeterPopover>
	);
}

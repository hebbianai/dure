import type { Ref } from "react";
import { accountMenuLimit } from "@/components/usage/AccountMenuLabel";
import {
	ProviderUsagePopoverContent,
	type UsagePopoverAccount,
	type UsageRefreshAction,
} from "@/components/usage/ProviderUsagePopoverContent";
import { UsageMeterPopover } from "@/components/usage/UsageMeterPopover";
import { useCodexUsageView } from "@/components/usage/useProviderUsageState";
import { t } from "@/lib/i18n";
import type { UsageRecentReport } from "@/lib/ipc";
import { codexAccountMeter } from "@/lib/usage/accountUsageMeter";
import { accountSnapshotForCredential } from "@/lib/usage/accountUsageSnapshots";
import { limitReached } from "@/lib/usage/usageMeter";
import {
	codexCreditsLabel,
	codexResetCreditsLabel,
} from "@/lib/usage/usageLabels";

export function CodexUsagePopover({
	u5,
	u24,
	nowSec,
	refresh,
	onAddAccount,
	triggerRef,
	restoreFocusOnClose = true,
}: {
	u5: UsageRecentReport;
	u24: UsageRecentReport | null;
	nowSec: number;
	refresh?: UsageRefreshAction;
	onAddAccount: () => void;
	triggerRef?: Ref<HTMLButtonElement>;
	restoreFocusOnClose?: boolean;
}) {
	const view = useCodexUsageView(u5, u24, nowSec);
	const accountLimit = (profile: UsagePopoverAccount) => {
		const accountSnapshot = accountSnapshotForCredential(
			u5.codexAccountSnapshots,
			profile.id,
		);
		const accountMeter = codexAccountMeter(
			u5.codexAccounts,
			u5.codexAccountSnapshots,
			profile.id,
			nowSec,
		);
		return {
			pct: null,
			reset: null,
			...accountMenuLimit(accountMeter, nowSec, t("usage.codex.separateModel")),
			credits: [
				codexResetCreditsLabel(accountSnapshot, nowSec),
				codexCreditsLabel(
					accountSnapshot,
					nowSec,
					limitReached(accountMeter?.pct),
				),
			],
		};
	};

	return (
		<UsageMeterPopover
			provider="codex"
			triggerRef={triggerRef}
			restoreFocusOnClose={restoreFocusOnClose}
			pct={view.pct}
			tip={view.tip}
			dataSlot="codex-usage-popover"
		>
			<ProviderUsagePopoverContent
				provider="codex"
				onAddAccount={onAddAccount}
				title="Codex"
				refresh={refresh}
				accountLimit={accountLimit}
				view={view}
			/>
		</UsageMeterPopover>
	);
}

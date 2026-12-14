import type { Ref } from "react";
import { accountMenuLimit } from "@/components/usage/AccountMenuLabel";
import {
	ProviderUsagePopoverContent,
	type UsagePopoverAccount,
	type UsageRefreshAction,
} from "@/components/usage/ProviderUsagePopoverContent";
import { UsageMeterPopover } from "@/components/usage/UsageMeterPopover";
import { useClaudeUsageView } from "@/components/usage/useProviderUsageState";
import { t } from "@/lib/i18n";
import type { ClaudeCollectorState, UsageRecentReport } from "@/lib/ipc";
import { claudeAccountMeter } from "@/lib/usage/accountUsageMeter";

export function ClaudeUsagePopover({
	u5,
	u24,
	nowSec,
	collector,
	installing,
	onInstall,
	refresh,
	onAddAccount,
	triggerRef,
	restoreFocusOnClose = true,
}: {
	u5: UsageRecentReport;
	u24: UsageRecentReport | null;
	nowSec: number;
	collector: ClaudeCollectorState | null;
	installing: boolean;
	onInstall: () => void;
	refresh?: UsageRefreshAction;
	onAddAccount: () => void;
	triggerRef?: Ref<HTMLButtonElement>;
	restoreFocusOnClose?: boolean;
}) {
	const view = useClaudeUsageView(u5, u24, nowSec, collector);
	const accountLimit = (profile: UsagePopoverAccount) =>
		accountMenuLimit(
			claudeAccountMeter(
				u5.claudeAccounts,
				u5.claudeAccountSnapshots,
				profile.id,
				profile.dir,
				nowSec,
			),
			nowSec,
			t("usage.limit.separateModel"),
		);

	return (
		<UsageMeterPopover
			provider="claude"
			triggerRef={triggerRef}
			restoreFocusOnClose={restoreFocusOnClose}
			pct={view.pct}
			tip={view.tip}
			dataSlot="claude-usage-popover"
		>
			<ProviderUsagePopoverContent
				provider="claude"
				onAddAccount={onAddAccount}
				title="Claude"
				refresh={refresh}
				accountLimit={accountLimit}
				view={view}
				install={{ installing, onInstall }}
			/>
		</UsageMeterPopover>
	);
}

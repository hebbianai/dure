import { useAccountUsageReport } from "@/components/usage/useAccountUsageReport";
import { t } from "@/lib/i18n";
import { usageDurationLabel } from "@/lib/usage/usageLabels";
import { fmtReset } from "@/lib/usage/usageMeter";
import {
	accountQuotaGroups,
	exhaustedQuotaGroup,
	reportsQuotaGroups,
} from "@/lib/usage/quotaGroup";
import type { AccountProfile, Provider } from "@/types";

/** The launch pills' warning that the chosen model's quota is used up on the
 * Agent's account, and until when (#1925): a hint from the account's latest
 * usage reading, which never stops the launch or picks another account. Only
 * a provider that reports quotas per group of models has one, and only for
 * its Dure accounts; a launch without a model reads no group. */
export function useModelQuotaNote(
	provider: Provider,
	account: AccountProfile | undefined,
	model: string | null,
): string | undefined {
	const report = useAccountUsageReport(
		provider,
		reportsQuotaGroups(provider) && account !== undefined && model !== null,
	);
	if (!report || !account) return undefined;
	const nowSec = Date.now() / 1000;
	const limit = exhaustedQuotaGroup(
		accountQuotaGroups(provider, report, account.id),
		model,
		nowSec,
	);
	if (!limit) return undefined;
	const reached = t("agents.launch.quotaLimit", {
		account: account.name,
		group: limit.group,
	});
	const reset = usageDurationLabel(fmtReset(limit.resetsAt, nowSec));
	return reset ? `${reached} · ${t("usage.reset.inlineShort", { reset })}` : reached;
}

import { useEffect, useState } from "react";
import { useNowTick } from "@/components/spaces/useNowTick";
import { modelQuotaReadings } from "@/lib/agents/launchCatalogs";
import { useWorkspaceVisible } from "@/components/workspace/useWorkspaceVisible";
import { type UsageRecentReport, usageRecent } from "@/lib/ipc";
import { t } from "@/lib/i18n";
import { usageDurationLabel } from "@/lib/usage/usageLabels";
import { fmtReset } from "@/lib/usage/usageMeter";
import {
	accountQuotaGroups,
	exhaustedQuotaGroup,
	reportsQuotaGroups,
} from "@/lib/usage/quotaGroup";
import type { AccountProfile, Provider } from "@/types";

/** How often a pane on screen reads the shared usage snapshot again, as the
 * usage view does; the app's account check renews the readings behind it. */
const QUOTA_NOTE_REFRESH_MS = 2 * 60_000;

/** The launch pills' warning that the chosen model's quota is used up on the
 * Agent's account, and until when (#1925). The menu shares this snapshot
 * so only the affected group is muted. A launch without a model reads no
 * group, as does one without a Dure account. */
export function useModelQuotaNote(
	provider: Provider,
	account: AccountProfile | undefined,
	model: string | null,
) {
	const enabled =
		reportsQuotaGroups(provider) && account !== undefined && model !== null;
	const [report, setReport] = useState<UsageRecentReport | null>(null);
	const visible = useWorkspaceVisible();
	useEffect(() => {
		if (!enabled) setReport(null);
		if (!enabled || !visible) return;
		let current = true;
		// Usage is advisory: a failed read leaves the pills as they are.
		const read = () =>
			void usageRecent(5).then(
				(next) => {
					if (current) setReport(next);
				},
				() => {},
			);
		read();
		const timer = setInterval(read, QUOTA_NOTE_REFRESH_MS);
		return () => {
			current = false;
			clearInterval(timer);
		};
	}, [enabled, visible]);
	const now = useNowTick(enabled && !!report && visible);
	if (!enabled || !report || !account) return {};
	const usage = accountQuotaGroups(provider, report, account.id);
	const { readings } = modelQuotaReadings(usage, account.name, now);
	const nowSec = now / 1000;
	const limit = exhaustedQuotaGroup(usage, model, nowSec);
	if (!limit) return { readings };
	const reached = t("agents.launch.quotaLimit", {
		account: account.name,
		group: limit.group,
	});
	const reset = usageDurationLabel(fmtReset(limit.resetsAt, nowSec));
	return { readings, note: reset ? `${reached} · ${t("usage.reset.inlineShort", { reset })}` : reached };
}

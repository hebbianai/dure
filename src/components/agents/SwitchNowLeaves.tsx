import { useSessionBackgroundWork } from "@/components/agents/useAgentBackgroundWork";
import { backgroundWorkHiddenCount } from "@/lib/agents/backgroundWorkRows";
import {
	type BackgroundWorkSession,
	backgroundWorkRows,
} from "@/lib/agents/chat/backgroundWork";
import { t } from "@/lib/i18n";

/** Names shown at most: the menu stays short, and the rest is counted. */
const NAMED = 5;

/** What "Interrupt and switch now" loses besides the turn, by name (#2961):
 * work an agent left running can hold its waiting switch for good, and its
 * person agrees to lose only what they can read. A script it started may run
 * on by itself, so this doesn't say the work ends. Mounted while the menu is
 * open, so nothing is read otherwise; absent when none is known to run. */
export function SwitchNowLeaves({ session }: { session: BackgroundWorkSession }) {
	const list = useSessionBackgroundWork(session);
	if (!list || list.items.length === 0) return null;
	const rows = backgroundWorkRows(list, Date.now()).slice(0, NAMED);
	const hidden = backgroundWorkHiddenCount(list.counts, rows.length);
	return (
		<span className="flex flex-col gap-1 text-[10px] leading-tight whitespace-normal wrap-anywhere text-muted-foreground">
			<span>{t("agents.account.switchNowLeaves")}</span>
			{rows.map(({ id, kind, label }) => (
				<span key={`${kind}:${id}`}>{label}</span>
			))}
			{hidden > 0 && (
				<span>{t("agents.backgroundWork.more", { n: hidden })}</span>
			)}
		</span>
	);
}

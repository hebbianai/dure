import { t } from "@/lib/i18n";
import type { AccountUse } from "@/lib/settings/agentAccountUsage";
import { cn } from "@/lib/utils";

export function AccountUsageSummary({ use }: { use: AccountUse }) {
	if (!use || (!use.lines.length && use.note)) return null;
	if (!use.lines.length) return <span className="text-xs text-muted-foreground">{t("usage.account.notCheckedYet")}</span>;
	return (
		<span className="flex flex-wrap items-center justify-end gap-x-4 gap-y-1 text-xs text-muted-foreground">
			{use.lines.map((line) => (
				<span
					key={line.id}
					data-slot={line.separate ? "account-usage-separate-limit" : "account-usage-summary"}
					className={cn("inline-flex items-center gap-1.5", use.full && !line.separate && "text-status-warn")}
				>
					{line.label}
					{line.pct != null && (
						<>
							<span aria-hidden className="h-1 w-10 overflow-hidden rounded-full bg-glass-tint-selected">
								<span className="block h-full rounded-full bg-foreground/60" style={{ width: `${line.pct}%` }} />
							</span>
							<span className="w-8 text-right tabular-nums text-foreground">{Math.round(line.pct)}%</span>
						</>
					)}
				</span>
			))}
		</span>
	);
}

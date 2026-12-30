import { KeepWhole } from "@/components/common/KeepWhole";
import { Titled } from "@/components/ui/tooltip";
import {
	type AccountMenuLimit,
	menuPercent,
} from "@/lib/usage/accountMenuLimit";
import { cn } from "@/lib/utils";

/** Keep account identity separate from secondary usage or login information.
 * `secondary` follows the name, quieter: what tells apart logins that share
 * it, such as an unnamed login's ID. */
export function AccountMenuLabel({
	label,
	secondary,
	limit,
	detail,
	detailTone = "muted",
	expiry,
}: {
	label: string;
	secondary?: string;
	limit?: AccountMenuLimit | null;
	detail?: string;
	detailTone?: "muted" | "warn";
	expiry?: string;
}) {
	const lines: AccountMenuLimit["lines"] = detail
		? [{ id: "general", label: detail, pct: null, whole: [] }]
		: (limit?.lines ?? []);
	return (
		<span className="flex min-w-0 flex-1 flex-col gap-0.5">
			<span className="flex min-w-0 flex-wrap items-baseline gap-x-1.5 gap-y-0.5">
				<Titled title={label}>
					<span
						data-slot="account-menu-label"
						className="min-w-0 truncate text-xs"
					>
						{label}
					</span>
				</Titled>
				{secondary && (
					<span
						data-slot="account-menu-secondary"
						className="min-w-0 max-w-full shrink-0 font-mono text-meta text-muted-foreground"
					>
						{secondary}
					</span>
				)}
			</span>
			{lines.map((line) => (
				<span
					key={line.id}
					data-slot={
						line.id === "general"
							? "account-menu-detail"
							: "account-menu-separate-limit"
					}
					className={cn(
						"flex min-w-0 items-baseline justify-between gap-3 text-meta leading-snug",
						detail && detailTone === "warn"
							? "text-status-warn"
							: "text-muted-foreground",
					)}
				>
					<span className="min-w-0 whitespace-normal break-words">
						<KeepWhole text={line.label} name={line.whole} />
						{line.warning && (
							<>
								{" · "}
								<span className="inline-block max-w-full text-status-warn">
									<KeepWhole
										text={line.warning.text}
										name={line.warning.time}
									/>
								</span>
							</>
						)}
					</span>
					{line.pct != null && (
						<span className="shrink-0 font-mono tabular-nums">
							{menuPercent(line.pct)}
						</span>
					)}
				</span>
			))}
			{!detail && limit?.credits && (
				<span className="flex flex-wrap gap-x-3 gap-y-0.5 whitespace-normal break-words text-meta leading-snug text-muted-foreground tabular-nums">
					{limit.credits.map((credit) => (
						<span key={credit}>{credit}</span>
					))}
				</span>
			)}
			{expiry && (
				<span
					data-slot="account-menu-expiry"
					className="whitespace-normal text-meta leading-snug text-status-warn"
				>
					{expiry}
				</span>
			)}
			{!detail && limit?.note && (
				<Titled title={limit.note.hint}>
					<span
						data-slot="account-menu-usage-note"
						className="whitespace-normal text-meta leading-snug text-muted-foreground"
					>
						<KeepWhole text={limit.note.label} name={limit.note.time} />
					</span>
				</Titled>
			)}
		</span>
	);
}

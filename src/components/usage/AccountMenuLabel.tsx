import { Titled } from "@/components/ui/tooltip";
import { currentLang, t } from "@/lib/i18n";
import type { AccountUsageMeter } from "@/lib/usage/accountUsageMeter";
import {
	type AccountLimitLine,
	accountLimitLines,
	uncheckedUsageNote,
	usageDurationLabel,
	usageResetLabel,
} from "@/lib/usage/usageLabels";

export interface AccountMenuLimit {
	pct: number | null;
	reset: string | null;
	credits?: readonly string[];
	/** Separate limits, such as a model's own weekly window. */
	separate?: readonly AccountLimitLine[];
	/** Why the numbers are not current, under them, and what renews them,
	 * as its tooltip. */
	note?: { label: string; hint: string };
}

const percent = (pct: number) => `${Math.round(pct)}%`;

/** An account's meter as its menu row shows it. `fallbackName` names a
 * separate limit the provider gave no name. A general window that reset
 * with no reading since takes the reset phrase's place, without a share. */
export function accountMenuLimit(
	meter: AccountUsageMeter | null,
	nowSec: number,
	fallbackName = t("usage.limit.separateModel"),
): AccountMenuLimit | null {
	if (!meter) return null;
	const language = currentLang();
	const lines = accountLimitLines(meter, fallbackName, nowSec, language);
	return {
		pct: meter.pct,
		reset:
			lines.generalReset?.label ??
			usageResetLabel(usageDurationLabel(meter.resetLabel)),
		separate: lines.separate,
		...(meter.unchecked
			? { note: uncheckedUsageNote(meter.unchecked, nowSec, language) }
			: {}),
	};
}

/** The limit's phrases for an accessible description of the row. */
export function accountMenuLimitDescription(
	limit: AccountMenuLimit | null,
): string {
	return [
		limit?.reset,
		limit?.pct != null ? percent(limit.pct) : null,
		...(limit?.separate ?? []).map((separate) =>
			separate.pct == null
				? separate.label
				: `${separate.label} ${percent(separate.pct)}`,
		),
		...(limit?.credits ?? []),
		limit?.note?.label,
		limit?.note?.hint,
	]
		.filter((value): value is string => value != null)
		.join(" · ");
}

/** Keep account identity separate from secondary usage or login information. */
export function AccountMenuLabel({
	label,
	limit,
	detail,
}: {
	label: string;
	limit?: AccountMenuLimit | null;
	detail?: string;
}) {
	return (
		<span className="flex min-w-0 flex-1 flex-col gap-0.5">
			<Titled title={label}>
				<span data-slot="account-menu-label" className="truncate text-xs">
					{label}
				</span>
			</Titled>
			{(detail || limit?.reset || limit?.pct != null) && (
				<span
					data-slot="account-menu-detail"
					className="flex min-w-0 items-baseline justify-between gap-3 text-meta leading-snug text-muted-foreground"
				>
					<span className="min-w-0 whitespace-normal break-words">
						{detail ?? limit?.reset}
					</span>
					{!detail && limit?.pct != null && (
						<span className="shrink-0 font-mono tabular-nums">
							{percent(limit.pct)}
						</span>
					)}
				</span>
			)}
			{!detail &&
				limit?.separate?.map((separate) => (
					<span
						key={separate.id}
						data-slot="account-menu-separate-limit"
						className="flex min-w-0 items-baseline justify-between gap-3 text-meta leading-snug text-muted-foreground"
					>
						<span className="min-w-0 whitespace-normal break-words">
							{separate.label}
						</span>
						{separate.pct != null && (
							<span className="shrink-0 font-mono tabular-nums">
								{percent(separate.pct)}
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
			{!detail && limit?.note && (
				<Titled title={limit.note.hint}>
					<span
						data-slot="account-menu-usage-note"
						className="truncate text-meta leading-snug text-muted-foreground"
					>
						{limit.note.label}
					</span>
				</Titled>
			)}
		</span>
	);
}

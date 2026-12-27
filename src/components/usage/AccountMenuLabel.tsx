import { Titled } from "@/components/ui/tooltip";
import { currentLang, t } from "@/lib/i18n";
import { momentLabel } from "@/lib/ui/moment";
import {
	type AccountUsageMeter,
	tightestSeparateLimit,
} from "@/lib/usage/accountUsageMeter";
import {
	type AccountLimitLine,
	accountLimitLines,
	uncheckedUsageNote,
	usageDurationLabel,
	usageResetLabel,
} from "@/lib/usage/usageLabels";
import { separateLimitReading } from "@/lib/usage/usageMeter";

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

/** An account with no limit over every model, such as Antigravity's: its
 * tightest quota as one line (`Gemini Models · 5 hours · 23% · resets in
 * 2h 10m`). Null for an account with such a limit, or with no quota read. */
function tightestQuotaLine(
	meter: AccountUsageMeter,
	fallbackName: string,
): string | null {
	const limit = tightestSeparateLimit(meter);
	if (!limit) return null;
	const tightest = separateLimitReading(limit);
	const reset = usageDurationLabel(tightest.resetLabel);
	return [
		tightest.limitName ?? fallbackName,
		tightest.window === "weekly"
			? t("usage.window.weekly")
			: tightest.window === "5h"
				? t("usage.window.fiveHour")
				: null,
		percent(tightest.pct),
		reset ? t("usage.reset.inlineShort", { reset }) : null,
	]
		.filter((part): part is string => part != null)
		.join(" · ");
}

/** An account's meter as its menu row shows it. `fallbackName` names a
 * separate limit the provider gave no name. A general window that reset
 * with no reading since takes the reset phrase's place, without a share. */
export function accountMenuLimit(
	meter: AccountUsageMeter | null,
	nowSec: number,
	fallbackName = t("usage.limit.another"),
): AccountMenuLimit | null {
	if (!meter) return null;
	const language = currentLang();
	const note = meter.unchecked
		? { note: uncheckedUsageNote(meter.unchecked, nowSec, language) }
		: {};
	const { full } = meter;
	const warning = full && [
		full.window === "5h" ? t("usage.window.fiveHour") : t("usage.window.weekly"),
		full.scope,
		t("usage.limit.fullUntil", { time: momentLabel(full.resetsAtMs, nowSec * 1000) }),
	].filter(Boolean).join(" · ");
	const tightest = tightestQuotaLine(meter, fallbackName);
	if (tightest) return { pct: null, reset: warning ?? tightest, ...note };
	const lines = accountLimitLines(meter, fallbackName, nowSec, language);
	return {
		pct: meter.pct,
		reset:
			(!full?.scope ? warning : undefined) ??
			lines.generalReset?.label ??
			usageResetLabel(usageDurationLabel(meter.resetLabel)),
		separate: lines.separate.map((line) =>
			warning && line.id === `model:${full?.scope}` ? { ...line, label: warning } : line,
		),
		...note,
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

/** Keep account identity separate from secondary usage or login information.
 * `secondary` follows the name, quieter: what tells apart logins that share
 * it, such as an unnamed login's ID. */
export function AccountMenuLabel({
	label,
	secondary,
	limit,
	detail,
}: {
	label: string;
	secondary?: string;
	limit?: AccountMenuLimit | null;
	detail?: string;
}) {
	return (
		<span className="flex min-w-0 flex-1 flex-col gap-0.5">
			<span className="flex min-w-0 items-baseline gap-1.5">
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
						className="shrink-0 font-mono text-meta text-muted-foreground"
					>
						{secondary}
					</span>
				)}
			</span>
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

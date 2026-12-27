import { currentLang, type Lang, t } from "@/lib/i18n";
import {
	CLOCK,
	daysBefore,
	formatMomentIn,
	momentLabelIn,
} from "@/lib/ui/clockMoment";
import {
	type AccountUsageMeter,
	tightestSeparateLimit,
} from "./accountUsageMeter";
import {
	type AccountLimitLine,
	accountLimitLines,
	uncheckedUsageNote,
	usageDurationParts,
	usageResetLabel,
	usageWindowLabel,
} from "./usageLabels";
import { separateLimitReading } from "./usageMeter";

interface MenuLine extends AccountLimitLine {
	warning?: { text: string; time: string };
}

export interface AccountMenuLimit {
	lines: readonly MenuLine[];
	credits?: readonly string[];
	note?: ReturnType<typeof uncheckedUsageNote>;
}

export const menuPercent = (pct: number) => `${Math.round(pct)}%`;

/** A short weekday before the clock. The combined formatter puts it in
 * brackets in Korean and Japanese and runs it into the hour in Chinese. */
function fullUntilTime(language: Lang, ms: number, nowMs: number): string {
	const days = daysBefore(ms, nowMs);
	if (days >= 0 || days <= -7 || !["ko", "ja", "zh"].includes(language))
		return momentLabelIn(language, ms, nowMs);
	const day = formatMomentIn(
		language,
		"shortWeekday",
		{ weekday: "short" },
		ms,
	);
	const time =
		language === "zh"
			? formatMomentIn(
					language,
					"paddedClock",
					{ ...CLOCK, hour: "2-digit" },
					ms,
				)
			: formatMomentIn(language, "clock", CLOCK, ms);
	return `${day} ${time}`;
}

/** An account with quotas but no general reading shows just one line. */
function tightestQuotaLine(
	meter: AccountUsageMeter,
	fallbackName: string,
): MenuLine | null {
	const limit = tightestSeparateLimit(meter);
	if (!limit) return null;
	const tightest = separateLimitReading(limit);
	const parts = usageDurationParts(tightest.resetLabel);
	const period = usageWindowLabel(tightest.window);
	const label = [
		tightest.limitName ?? fallbackName,
		period,
		menuPercent(tightest.pct),
		parts.length
			? t("usage.reset.inlineShort", { reset: parts.join(" ") })
			: null,
	]
		.filter(Boolean)
		.join(" · ");
	return {
		id: "general",
		label,
		pct: null,
		whole: period && tightest.window === "5h" ? [period, ...parts] : parts,
	};
}

function menuLines(
	meter: AccountUsageMeter,
	fallbackName: string,
	nowSec: number,
	language: Lang,
): MenuLine[] {
	const tightest = tightestQuotaLine(meter, fallbackName);
	if (tightest) return [tightest];
	const { generalReset, separate } = accountLimitLines(
		meter,
		fallbackName,
		nowSec,
		language,
	);
	const parts = usageDurationParts(meter.resetLabel);
	const general: MenuLine = {
		id: "general",
		pct: meter.pct,
		label: generalReset?.label ?? usageResetLabel(parts.join(" ")) ?? "",
		whole: generalReset?.whole ?? parts,
	};
	return general.label || general.pct != null
		? [general, ...separate]
		: separate;
}

/** One order for the visible row and its accessible description. The meter
 * already chose the full window whose reset lets this model run again. */
export function accountMenuLimit(
	meter: AccountUsageMeter | null,
	nowSec: number,
	fallbackName = t("usage.limit.another"),
): AccountMenuLimit | null {
	if (!meter) return null;
	const language = currentLang();
	const note = meter.unchecked
		? uncheckedUsageNote(meter.unchecked, nowSec, language)
		: undefined;
	const lines = menuLines(meter, fallbackName, nowSec, language);
	const { full } = meter;
	if (!full) return { lines, note };

	const time = fullUntilTime(language, full.resetsAtMs, nowSec * 1000);
	const period = usageWindowLabel(full.window === "5h" ? "5h" : "weekly");
	// A quota-only account has just the summary line. Beside a general
	// reading, replace the matching model or group in its own period.
	const scoped =
		full.scope && meter.pct != null
			? meter.separate.find(
					(limit) =>
						limit.limitName === full.scope && limit.window === full.window,
				)
			: undefined;
	const id = scoped?.limitId ?? "general";
	const first: MenuLine = {
		id,
		label: [period, full.scope].filter(Boolean).join(" · "),
		pct: scoped?.pct ?? meter.pct,
		whole: period && full.window === "5h" ? [period] : [],
		warning: { text: t("usage.limit.fullUntil", { time }), time },
	};
	return { lines: [first, ...lines.filter((line) => line.id !== id)], note };
}

export function accountMenuLimitDescription(
	limit: AccountMenuLimit | null,
): string {
	if (!limit) return "";
	return [
		...limit.lines.map((line) => {
			const text = [line.label, line.warning?.text].filter(Boolean).join(" · ");
			if (line.pct == null) return text;
			return [text, menuPercent(line.pct)]
				.filter(Boolean)
				.join(line.id === "general" ? " · " : " ");
		}),
		...(limit.credits ?? []),
		limit.note?.label,
		limit.note?.hint,
	]
		.filter(Boolean)
		.join(" · ");
}

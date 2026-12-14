// A day line's words in the Channels view, in the reader's language.
import { t } from "@/lib/i18n";
import { daysBefore, formatMoment } from "@/lib/ui/moment";

/** A day as a person reads it: "Today", "Yesterday", a weekday within the
 * last week, else a date, with its year only when it is another year. */
export function dayLabel(dayStartMs: number, nowMs: number): string {
	const days = daysBefore(dayStartMs, nowMs);
	if (days === 0) return t("team.day.today");
	if (days === 1) return t("team.day.yesterday");
	if (days > 1 && days < 7) return formatMoment("weekday", { weekday: "long" }, dayStartMs);
	const sameYear = new Date(dayStartMs).getFullYear() === new Date(nowMs).getFullYear();
	return sameYear
		? formatMoment("date", { month: "short", day: "numeric" }, dayStartMs)
		: formatMoment("dateYear", { year: "numeric", month: "short", day: "numeric" }, dayStartMs);
}

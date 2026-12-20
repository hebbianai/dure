// A day line's words in the Channels view, in the reader's language.
import { currentLang, t } from "@/lib/i18n";
import { dayLabelIn } from "@/lib/ui/clockMoment";

/** `dayLabelIn` the reader's language. */
export function dayLabel(dayStartMs: number, nowMs: number): string {
	return dayLabelIn(currentLang(), dayStartMs, nowMs, {
		today: t("team.day.today"),
		yesterday: t("team.day.yesterday"),
	});
}

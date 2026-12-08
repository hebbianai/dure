// Times in the Channels view, in the reader's language: a clock time for a
// message, and a day line's words.
import { currentLang, t } from "@/lib/i18n";

const DAY_MS = 24 * 60 * 60_000;

/** One formatter per language: a long timeline asks for hundreds of times. */
const clocks = new Map<string, Intl.DateTimeFormat>();

export function clockTime(ms: number): string {
	const lang = currentLang();
	let clock = clocks.get(lang);
	if (!clock) {
		clock = new Intl.DateTimeFormat(lang, { hour: "numeric", minute: "2-digit" });
		clocks.set(lang, clock);
	}
	return clock.format(ms);
}

/** "Today", "Yesterday", a weekday within the week, or a date. */
export function dayLabel(dayStartMs: number, nowMs: number): string {
	const today = new Date(nowMs);
	today.setHours(0, 0, 0, 0);
	const days = Math.round((today.getTime() - dayStartMs) / DAY_MS);
	if (days === 0) return t("team.day.today");
	if (days === 1) return t("team.day.yesterday");
	const sameYear = new Date(dayStartMs).getFullYear() === today.getFullYear();
	return new Intl.DateTimeFormat(currentLang(), {
		weekday: days < 7 ? "long" : "short",
		...(days < 7 ? {} : { month: "short", day: "numeric" }),
		...(sameYear ? {} : { year: "numeric" }),
	}).format(dayStartMs);
}

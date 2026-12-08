// Times in the Channels view, in the reader's language: a clock time for a
// message, a moment that says its day once it is not today, and a day
// line's words.
import { currentLang, t } from "@/lib/i18n";

const DAY_MS = 24 * 60 * 60_000;

/** One formatter per language and shape: a long timeline asks for hundreds. */
const formats = new Map<string, Intl.DateTimeFormat>();

function format(shape: string, options: Intl.DateTimeFormatOptions, ms: number): string {
	const key = `${currentLang()}\u0000${shape}`;
	let formatter = formats.get(key);
	if (!formatter) {
		formatter = new Intl.DateTimeFormat(currentLang(), options);
		formats.set(key, formatter);
	}
	return formatter.format(ms);
}

const CLOCK: Intl.DateTimeFormatOptions = { hour: "numeric", minute: "2-digit" };

export function clockTime(ms: number): string {
	return format("clock", CLOCK, ms);
}

function localDayStart(ms: number): number {
	const day = new Date(ms);
	day.setHours(0, 0, 0, 0);
	return day.getTime();
}

/** Whole local days from `ms`'s day back from `nowMs`'s day. */
function daysBefore(ms: number, nowMs: number): number {
	return Math.round((localDayStart(nowMs) - localDayStart(ms)) / DAY_MS);
}

/** A day as a person reads it: "Today", "Yesterday", a weekday within the
 * last week, else a date, with its year only when it is another year. */
export function dayLabel(dayStartMs: number, nowMs: number): string {
	const days = daysBefore(dayStartMs, nowMs);
	if (days === 0) return t("team.day.today");
	if (days === 1) return t("team.day.yesterday");
	if (days > 1 && days < 7) return format("weekday", { weekday: "long" }, dayStartMs);
	const sameYear = new Date(dayStartMs).getFullYear() === new Date(nowMs).getFullYear();
	return sameYear
		? format("date", { month: "short", day: "numeric" }, dayStartMs)
		: format("dateYear", { year: "numeric", month: "short", day: "numeric" }, dayStartMs);
}

/** A moment beside a line that has no day line of its own (a thread's last
 * reply, when a limit ends): its time today, else its day and time. */
export function momentLabel(ms: number, nowMs: number): string {
	const days = daysBefore(ms, nowMs);
	if (days === 0) return clockTime(ms);
	if (Math.abs(days) < 7) {
		return format("weekdayClock", { weekday: "short", ...CLOCK }, ms);
	}
	return format("dateClock", { month: "short", day: "numeric", ...CLOCK }, ms);
}

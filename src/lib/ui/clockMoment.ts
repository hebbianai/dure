// A moment as a clock shows it, in the language the caller names. The desktop
// reads its own language through `moment.ts`; the phone passes its own and
// takes none of the desktop's catalogs with it.

const DAY_MS = 24 * 60 * 60_000;

/** One formatter per language and shape: a long timeline asks for hundreds. */
const formats = new Map<string, Intl.DateTimeFormat>();

/** `ms` formatted in `language` with `options`, which `shape` names. */
export function formatMomentIn(
	language: string,
	shape: string,
	options: Intl.DateTimeFormatOptions,
	ms: number,
): string {
	const key = `${language}\u0000${shape}`;
	let formatter = formats.get(key);
	if (!formatter) {
		formatter = new Intl.DateTimeFormat(language, options);
		formats.set(key, formatter);
	}
	return formatter.format(ms);
}

export const CLOCK: Intl.DateTimeFormatOptions = { hour: "numeric", minute: "2-digit" };
/** A moment within a week. */
export const WEEKDAY_CLOCK: Intl.DateTimeFormatOptions = { weekday: "short", ...CLOCK };
/** Any other moment. */
export const DATE_CLOCK: Intl.DateTimeFormatOptions = { month: "short", day: "numeric", ...CLOCK };

function localDayStart(ms: number): number {
	const day = new Date(ms);
	day.setHours(0, 0, 0, 0);
	return day.getTime();
}

/** Whole local days from `ms`'s day back from `nowMs`'s day. */
export function daysBefore(ms: number, nowMs: number): number {
	return Math.round((localDayStart(nowMs) - localDayStart(ms)) / DAY_MS);
}

/** A day as a person reads it: the caller's words for today, yesterday and
 * (when supplied) tomorrow, a weekday within the last week, else a date,
 * with its year only when it is another year. */
export function dayLabelIn(
	language: string,
	dayStartMs: number,
	nowMs: number,
	words: { today: string; yesterday: string; tomorrow?: string },
): string {
	const days = daysBefore(dayStartMs, nowMs);
	if (days === 0) return words.today;
	if (days === 1) return words.yesterday;
	if (days === -1 && words.tomorrow !== undefined) return words.tomorrow;
	if (days > 1 && days < 7) return formatMomentIn(language, "weekday", { weekday: "long" }, dayStartMs);
	const sameYear = new Date(dayStartMs).getFullYear() === new Date(nowMs).getFullYear();
	return sameYear
		? formatMomentIn(language, "date", { month: "short", day: "numeric" }, dayStartMs)
		: formatMomentIn(language, "dateYear", { year: "numeric", month: "short", day: "numeric" }, dayStartMs);
}

/** A moment beside a line that has no day line of its own (a thread's last
 * reply, when a limit ends, when a conversation was summarized): its time
 * today, its weekday and time within a week, else its date and time. */
export function momentLabelIn(language: string, ms: number, nowMs: number): string {
	const days = daysBefore(ms, nowMs);
	if (days === 0) return formatMomentIn(language, "clock", CLOCK, ms);
	if (Math.abs(days) < 7) {
		return formatMomentIn(language, "weekdayClock", WEEKDAY_CLOCK, ms);
	}
	return dayAndClockIn(language, ms, nowMs);
}

/** `momentLabelIn`, which no line end splits. */
export function unbrokenMomentIn(language: string, ms: number, nowMs: number): string {
	return momentLabelIn(language, ms, nowMs)
		.replace(/ /g, "\u00a0")
		// Chinese, Japanese and Korean break between any two characters.
		.replace(/[\u3040-\u30ff\u4e00-\u9fff\uac00-\ud7af]/g, "\u2060$&\u2060")
		.replace(/^\u2060|\u2060$/g, "");
}

/** A moment to plan by: its time alone today, else its date and time. */
export function dayAndClockIn(language: string, ms: number, nowMs: number): string {
	return daysBefore(ms, nowMs) === 0
		? formatMomentIn(language, "clock", CLOCK, ms)
		: formatMomentIn(language, "dateClock", DATE_CLOCK, ms);
}

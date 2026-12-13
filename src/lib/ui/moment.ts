// A moment as a clock shows it, in the reader's language.
import { currentLang } from "@/lib/i18n";

const DAY_MS = 24 * 60 * 60_000;

/** One formatter per language and shape: a long timeline asks for hundreds. */
const formats = new Map<string, Intl.DateTimeFormat>();

/** `ms` formatted with `options`, which `shape` names. */
export function formatMoment(
	shape: string,
	options: Intl.DateTimeFormatOptions,
	ms: number,
): string {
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
	return formatMoment("clock", CLOCK, ms);
}

function localDayStart(ms: number): number {
	const day = new Date(ms);
	day.setHours(0, 0, 0, 0);
	return day.getTime();
}

/** Whole local days from `ms`'s day back from `nowMs`'s day. */
export function daysBefore(ms: number, nowMs: number): number {
	return Math.round((localDayStart(nowMs) - localDayStart(ms)) / DAY_MS);
}

/** A moment beside a line that has no day line of its own (a thread's last
 * reply, when a limit ends, when a conversation was summarized): its time
 * today, else its day and time. */
export function momentLabel(ms: number, nowMs: number): string {
	const days = daysBefore(ms, nowMs);
	if (days === 0) return clockTime(ms);
	if (Math.abs(days) < 7) {
		return formatMoment("weekdayClock", { weekday: "short", ...CLOCK }, ms);
	}
	return formatMoment("dateClock", { month: "short", day: "numeric", ...CLOCK }, ms);
}

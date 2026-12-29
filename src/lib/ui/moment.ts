// A moment as a clock shows it, in the reader's language (`clockMoment.ts`).
import { currentLang } from "@/lib/i18n";
import { CLOCK, formatMomentIn, momentLabelIn } from "@/lib/ui/clockMoment";
import { compactDurationIn, type DurationPart, timeUntilIn } from "@/lib/ui/compactDuration";

export { daysBefore } from "@/lib/ui/clockMoment";

/** `ms` formatted with `options`, which `shape` names. */
export function formatMoment(
	shape: string,
	options: Intl.DateTimeFormatOptions,
	ms: number,
): string {
	return formatMomentIn(currentLang(), shape, options, ms);
}

export function clockTime(ms: number): string {
	return formatMoment("clock", CLOCK, ms);
}

/** `momentLabelIn` the reader's language. */
export function momentLabel(ms: number, nowMs: number): string {
	return momentLabelIn(currentLang(), ms, nowMs);
}

/** `compactDurationIn` the reader's language. */
export function compactDuration(parts: readonly DurationPart[], display: "short" | "narrow" = "short"): string {
	return compactDurationIn(currentLang(), parts, display);
}

/** `timeUntilIn` the reader's language, from now. */
export function timeUntil(atMs: number): string {
	return timeUntilIn(currentLang(), atMs, Date.now());
}

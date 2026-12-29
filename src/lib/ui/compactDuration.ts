// A span of time in a few characters, in the language the caller names:
// "45 sec", "9 min", "1 hr 5 min" in English; "45초", "9분", "1시간 5분" in
// Korean. Each part is the language's own short unit (`Intl.NumberFormat`):
// never a letter put after a number by hand. It imports no store, i18n or
// React, so the phone's build can share it.

type DurationUnit = "day" | "hour" | "minute" | "second";
type UnitDisplay = "short" | "narrow";
export type DurationPart = readonly [value: number, unit: DurationUnit];

/** One formatter per language, unit and width: a list asks for one per row. */
const formats = new Map<string, Intl.NumberFormat>();

function unitIn(language: string, unit: DurationUnit, unitDisplay: UnitDisplay): Intl.NumberFormat {
	const key = `${language}\u0000${unit}\u0000${unitDisplay}`;
	let format = formats.get(key);
	if (!format) {
		format = new Intl.NumberFormat(language, { style: "unit", unit, unitDisplay, useGrouping: false });
		formats.set(key, format);
	}
	return format;
}

/** `parts`, the largest first, in `language`, a space between them. A part
 * that is zero is left out ("1 hr", not "1 hr 0 min"); when all are, the last
 * one says so ("0 sec"). */
export function compactDurationIn(language: string, parts: readonly DurationPart[], display: UnitDisplay = "short"): string {
	return durationPartsIn(language, parts, display).join(" ");
}

function durationPartsIn(language: string, parts: readonly DurationPart[], display: UnitDisplay = "short"): string[] {
	const counted = parts.filter(([value]) => value !== 0);
	const said = counted.length > 0 ? counted : parts.slice(-1);
	return said.map(([value, unit]) => unitIn(language, unit, display).format(value));
}

/** What is left until `atMs`: whole days from two days on, then whole hours, at least one. */
export function timeUntilIn(language: string, atMs: number, nowMs: number): string {
	const hours = Math.max(1, Math.floor((atMs - nowMs) / 3_600_000));
	return compactDurationIn(language, hours >= 48 ? [[Math.floor(hours / 24), "day"]] : [[hours, "hour"]]);
}

/** The Chat turn footer, including seconds below an hour. */
export function workedDurationIn(language: string, ms: number): string {
	const totalSeconds = Math.round(ms / 1000);
	if (totalSeconds < 60) return compactDurationIn(language, [[totalSeconds, "second"]]);
	const minutes = Math.floor(totalSeconds / 60);
	if (minutes < 60) return compactDurationIn(language, [[minutes, "minute"], [totalSeconds % 60, "second"]]);
	return compactDurationIn(language, [[Math.floor(minutes / 60), "hour"], [minutes % 60, "minute"]]);
}

/** Work's running time on both screens, in whole minutes. */
export function workedForIn(language: string, sinceMs: number | undefined, nowMs: number): string {
	const ms = sinceMs === undefined ? 0 : nowMs - sinceMs;
	if (ms < 60_000) return "";
	return ms < 3_600_000 ? compactDurationIn(language, [[Math.floor(ms / 60_000), "minute"]]) : workedDurationIn(language, ms);
}

const RAW_UNITS: Readonly<Record<string, DurationUnit>> = { d: "day", h: "hour", m: "minute", s: "second" };

/** The raw form a computer keeps or sends ("1d 2h", "45m"), in `language`.
 * Text that is not in that form comes back as it came: the computer's number
 * is still better than nothing. */
export function rawDurationIn(language: string, raw: string): string {
	return rawDurationPartsIn(language, raw).join(" ");
}

/** Each number with its unit, for a line that can wrap between parts. */
export function rawDurationPartsIn(language: string, raw: string): string[] {
	const parts: DurationPart[] = [];
	for (const word of raw.trim().split(/\s+/)) {
		const match = /^(\d+)([dhms])$/.exec(word);
		const unit = match ? RAW_UNITS[match[2] ?? ""] : undefined;
		if (!match || !unit) return [raw.trim()];
		parts.push([Number(match[1]), unit]);
	}
	return durationPartsIn(language, parts);
}

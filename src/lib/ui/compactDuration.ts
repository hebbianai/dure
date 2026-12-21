// A span of time in a few characters, in the language the caller names:
// "45s", "9m", "1h 05m" in English; "45초", "9분", "1시간 05분" in Korean.
// Each unit is the language's own narrow one, and the parts are joined as
// that language joins units (`Intl`): never a letter put after a number by
// hand. It imports no store, i18n or React, so the phone's build can share it.

type DurationUnit = "day" | "hour" | "minute" | "second";
export type DurationPart = readonly [value: number, unit: DurationUnit];

/** One formatter per language and shape: a list asks for one per row. */
const numbers = new Map<string, Intl.NumberFormat>();
const lists = new Map<string, Intl.ListFormat>();

function numberIn(language: string, unit: DurationUnit, padded: boolean): Intl.NumberFormat {
	const key = `${language}\u0000${unit}\u0000${padded ? 2 : 1}`;
	let format = numbers.get(key);
	if (!format) {
		format = new Intl.NumberFormat(language, {
			style: "unit",
			unit,
			unitDisplay: "narrow",
			minimumIntegerDigits: padded ? 2 : 1,
			useGrouping: false,
		});
		numbers.set(key, format);
	}
	return format;
}

/** `parts`, the largest first, in `language`. With `padded`, each part after
 * the first shows two digits, so a time that runs keeps its width ("2m 05s"). */
export function compactDurationIn(language: string, parts: readonly DurationPart[], padded = false): string {
	const said = parts.map(([value, unit], index) => numberIn(language, unit, padded && index > 0).format(value));
	if (said.length < 2) return said[0] ?? "";
	let list = lists.get(language);
	if (!list) {
		list = new Intl.ListFormat(language, { type: "unit", style: "narrow" });
		lists.set(language, list);
	}
	return list.format(said);
}

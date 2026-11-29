/** Dotted version parsing and ordering for update detection: provider CLI
 * output, registry versions and app release feeds.
 * Unparsable input is null and never produces an update signal — no false-positive notices. */

export interface ParsedVersion {
	readonly segments: readonly number[];
	/** The matched substring (e.g. "2.1.252"), not the full input. */
	readonly raw: string;
}

const VERSION_PATTERN = /\d+(?:\.\d+)+/;

export function extractVersion(
	input: string | null | undefined,
): ParsedVersion | null {
	if (!input) return null;
	const match = VERSION_PATTERN.exec(input);
	if (!match) return null;
	return {
		raw: match[0],
		segments: match[0]
			.split(".")
			.map((segment) => Number.parseInt(segment, 10)),
	};
}

export function compareVersions(a: ParsedVersion, b: ParsedVersion): number {
	const length = Math.max(a.segments.length, b.segments.length);
	for (let index = 0; index < length; index += 1) {
		const delta = (a.segments[index] ?? 0) - (b.segments[index] ?? 0);
		if (delta !== 0) return delta;
	}
	return 0;
}

/** True only when both inputs parse and `candidate` orders after `baseline`. */
export function isNewerVersion(
	candidate: string | null | undefined,
	baseline: string | null | undefined,
): boolean {
	const next = extractVersion(candidate);
	const current = extractVersion(baseline);
	return (
		next !== null && current !== null && compareVersions(next, current) > 0
	);
}

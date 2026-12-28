// Shared heavy-command turn wait helpers (#4860), free of React, store, or
// i18n imports so both desktop Work and mobile Work share one rule.

export const HEAVY_TURN_MIN_LIMIT = 1;
export const HEAVY_TURN_MAX_LIMIT = 64;
export const HEAVY_TURN_PROGRAM_MAX_BYTES = 64;

const MAX_UNIX_MS = 8_640_000_000_000_000;
const encoder = new TextEncoder();

/** Privacy-safe summary of a waiting `dure turn` command for one agent.
 * Carries only the executable's base name — never arguments or paths. */
export interface HeavyTurnWait {
	readonly program?: string;
	readonly ahead: number;
	readonly sinceMs: number;
}

function hasUnsafeControlOrSpace(value: string): boolean {
	for (let index = 0; index < value.length; index += 1) {
		const code = value.charCodeAt(index);
		if (code <= 0x20 || (code >= 0x7f && code <= 0x9f)) return true;
	}
	return /\s/u.test(value);
}

function validProgramName(value: string): string | undefined {
	const trimmed = value.trim();
	if (
		!trimmed ||
		trimmed === "." ||
		trimmed === ".." ||
		trimmed.includes("=") ||
		trimmed.includes("/") ||
		trimmed.includes("\\") ||
		hasUnsafeControlOrSpace(trimmed) ||
		encoder.encode(trimmed).byteLength > HEAVY_TURN_PROGRAM_MAX_BYTES
	) {
		return undefined;
	}
	return trimmed;
}

/** Extracts only the executable's base name from a display command string so
 * Work, notices, and the phone never show arguments, paths, or secrets. */
export function heavyTurnProgramName(command: string): string | undefined {
	const trimmed = command.trimStart();
	if (!trimmed) return undefined;
	let token = "";
	if (trimmed.startsWith("'")) {
		let index = 1;
		let closed = false;
		while (index < trimmed.length) {
			if (trimmed[index] === "'") {
				if (trimmed.slice(index, index + 4) === "'\\''") {
					token += "'";
					index += 4;
					continue;
				}
				closed = true;
				break;
			}
			token += trimmed[index];
			index += 1;
		}
		if (!closed) return undefined;
	} else if (trimmed.startsWith('"')) {
		let index = 1;
		let closed = false;
		while (index < trimmed.length) {
			if (trimmed[index] === "\\" && index + 1 < trimmed.length) {
				token += trimmed[index + 1];
				index += 2;
				continue;
			}
			if (trimmed[index] === '"') {
				closed = true;
				break;
			}
			token += trimmed[index];
			index += 1;
		}
		if (!closed) return undefined;
	} else {
		const end = trimmed.search(/\s/u);
		token = end === -1 ? trimmed : trimmed.slice(0, end);
	}
	const slash = Math.max(token.lastIndexOf("/"), token.lastIndexOf("\\"));
	const base = slash === -1 ? token : token.slice(slash + 1);
	return validProgramName(base);
}

/** Defensive parser for wire `heavyTurnWait` records (desktop and mobile). */
export function parseHeavyTurnWait(value: unknown): HeavyTurnWait | undefined {
	if (typeof value !== "object" || value === null || Array.isArray(value)) return undefined;
	const record = value as Record<string, unknown>;
	const { ahead, sinceMs, program } = record;
	if (
		typeof ahead !== "number" ||
		!Number.isSafeInteger(ahead) ||
		ahead < 1 ||
		typeof sinceMs !== "number" ||
		!Number.isSafeInteger(sinceMs) ||
		sinceMs < 1 ||
		sinceMs > MAX_UNIX_MS
	) {
		return undefined;
	}
	const safeProgram = typeof program === "string" ? validProgramName(program) : undefined;
	return {
		...(safeProgram ? { program: safeProgram } : {}),
		ahead,
		sinceMs,
	};
}

export function sameHeavyTurnWait(
	left: HeavyTurnWait | undefined,
	right: HeavyTurnWait | undefined,
): boolean {
	if (left === right) return true;
	if (!left || !right) return false;
	return (
		left.ahead === right.ahead &&
		left.sinceMs === right.sinceMs &&
		left.program === right.program
	);
}

/** Formats the single waiting line shown in Work rows and conversation bars,
 * e.g. `Waits for 1 other heavy command (2 min) · cargo`. */
export function formatHeavyTurnWait(
	wait: HeavyTurnWait,
	elapsed: string | undefined,
	labels: {
		readonly one: (count: number) => string;
		readonly other: (count: number) => string;
	},
): string {
	const base = wait.ahead === 1 ? labels.one(wait.ahead) : labels.other(wait.ahead);
	const timed = elapsed ? `${base} (${elapsed})` : base;
	return wait.program ? `${timed} · ${wait.program}` : timed;
}

/** Normalizes a numeric draft committed from Settings into `1..=64`. */
export function normalizeHeavyTurnLimit(raw: string, fallback: number): number {
	const parsed = Number.parseInt(raw.trim(), 10);
	if (!Number.isFinite(parsed)) {
		return Math.min(HEAVY_TURN_MAX_LIMIT, Math.max(HEAVY_TURN_MIN_LIMIT, Math.trunc(fallback)));
	}
	return Math.min(HEAVY_TURN_MAX_LIMIT, Math.max(HEAVY_TURN_MIN_LIMIT, parsed));
}

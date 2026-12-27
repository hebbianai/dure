export interface ParsedQaFlag {
	readonly raw: string;
	readonly tokens: ReadonlySet<string>;
	readonly pairs: ReadonlyMap<string, string>;
	readonly directives: ReadonlyMap<string, string>;
	readonly json: Record<string, unknown> | undefined;
}

const EMPTY_SET: ReadonlySet<string> = new Set();
const EMPTY_MAP: ReadonlyMap<string, string> = new Map();

const EMPTY_FLAG: ParsedQaFlag = Object.freeze({
	raw: "",
	tokens: EMPTY_SET,
	pairs: EMPTY_MAP,
	directives: EMPTY_MAP,
	json: undefined,
});

// Directives whose values are whole-line file paths or JSON payloads that may
// contain spaces and must never be split into standalone flag tokens.
const LINE_VALUE_KEYS = new Set([
	"localproject",
	"hmuxconversion-project",
	"hmuxcredential-profile",
	"agentremoval",
]);

/** Parse `/__qa_flag` content into exact tokens, `key=value` pairs,
 * `key:value` directives, or a JSON fixture object without substring matching. */
export function parseQaFlag(raw: string): ParsedQaFlag {
	const trimmed = raw.trim();
	if (!trimmed) return EMPTY_FLAG;

	if (trimmed.startsWith("{")) {
		try {
			const parsed: unknown = JSON.parse(trimmed);
			if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
				return {
					raw: trimmed,
					tokens: EMPTY_SET,
					pairs: EMPTY_MAP,
					directives: EMPTY_MAP,
					json: parsed as Record<string, unknown>,
				};
			}
		} catch {
			// Fall through to structured line/token parsing if not valid JSON.
		}
	}

	const tokens = new Set<string>();
	const pairs = new Map<string, string>();
	const directives = new Map<string, string>();

	for (const rawLine of trimmed.split(/\r?\n/u)) {
		const line = rawLine.trim();
		if (!line) continue;

		const linePair = line.match(/^([a-z0-9_-]+)=(.+)$/iu);
		if (
			linePair &&
			(LINE_VALUE_KEYS.has(linePair[1]) ||
				linePair[2].startsWith("{") ||
				linePair[2].startsWith("["))
		) {
			pairs.set(linePair[1], linePair[2].trim());
			continue;
		}

		for (const part of line.split(/\s+/u)) {
			if (!part) continue;
			const pair = part.match(/^([a-z0-9_-]+)=(.+)$/iu);
			if (pair) {
				pairs.set(pair[1], pair[2]);
				continue;
			}
			const directive = part.match(/^([a-z0-9_-]+):(.+)$/iu);
			if (directive) {
				directives.set(directive[1], directive[2]);
				continue;
			}
			tokens.add(part);
		}
	}

	return { raw: trimmed, tokens, pairs, directives, json: undefined };
}

export function asParsedQaFlag(flag: ParsedQaFlag | string): ParsedQaFlag {
	return typeof flag === "string" ? parseQaFlag(flag) : flag;
}

export interface ReadQaFlagOptions {
	/** Bypass the page-load cache for probes that poll or re-read mid-run updates. */
	fresh?: boolean;
	timeoutMs?: number;
	/** Throw instead of returning an empty flag when the endpoint is unavailable. */
	strict?: boolean;
}

let cachedInitialFlag: Promise<ParsedQaFlag> | null = null;

async function fetchQaFlag({
	fresh = false,
	timeoutMs,
	strict = false,
}: ReadQaFlagOptions = {}): Promise<ParsedQaFlag> {
	const init: RequestInit = {};
	if (fresh) init.cache = "no-store";
	if (timeoutMs !== undefined) init.signal = AbortSignal.timeout(timeoutMs);
	try {
		const response = await fetch("/__qa_flag", init);
		if (!response.ok) {
			if (strict) throw new Error("QA flag endpoint is unavailable");
			return EMPTY_FLAG;
		}
		return parseQaFlag(await response.text());
	} catch (error) {
		if (strict) throw error;
		return EMPTY_FLAG;
	}
}

/** Read `/__qa_flag` once per page load by default, or fetch a fresh snapshot
 * when a polling probe needs mid-run updates. */
export function readQaFlag(
	options?: ReadQaFlagOptions,
): Promise<ParsedQaFlag> {
	if (options?.fresh || options?.strict) {
		return fetchQaFlag(options);
	}
	if (!cachedInitialFlag) {
		cachedInitialFlag = fetchQaFlag(options);
	}
	return cachedInitialFlag;
}

export function resetQaFlagCacheForTest(): void {
	cachedInitialFlag = null;
}

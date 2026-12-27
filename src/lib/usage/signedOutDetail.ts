/**
 * Shared signed-out state parsing, merging, and formatting for desktop and
 * phone surfaces. Facts only — states when Dure first observed the sign-out
 * and the last signed-out fact it saw, without guessing why it happened.
 */

export type SignedOutObservation =
	| "login_refused"
	| "login_expired"
	| "not_signed_in"
	| "no_stored_login";

export interface SignedOutDetail {
	/** Epoch milliseconds when this signed-out stretch was first observed. */
	readonly sinceMs: number | null;
	/** The last signed-out fact Dure observed. */
	readonly lastSeen: SignedOutObservation | null;
}

const OBSERVATION_PRIORITY: Readonly<Record<SignedOutObservation, number>> = {
	login_refused: 4,
	login_expired: 3,
	not_signed_in: 2,
	no_stored_login: 1,
};

const OBSERVATIONS: ReadonlySet<string> = new Set(
	Object.keys(OBSERVATION_PRIORITY),
);

const CHECK_ERROR_OBSERVATION: Readonly<Record<string, SignedOutObservation>> =
	{
		claude_usage_login_rejected: "login_refused",
		codex_usage_login_expired: "login_expired",
		claude_usage_not_signed_in: "no_stored_login",
		codex_usage_not_signed_in: "no_stored_login",
		antigravity_usage_not_signed_in: "no_stored_login",
		grok_usage_not_signed_in: "no_stored_login",
	};

const OBSERVATION_COPY_KEY = {
	login_refused: "agents.status.signedOut.loginRefused",
	login_expired: "agents.status.signedOut.loginExpired",
	not_signed_in: "agents.status.signedOut.notSignedIn",
	no_stored_login: "agents.status.signedOut.noStoredLogin",
} as const satisfies Record<SignedOutObservation, string>;

const PROVIDER_DISPLAY_NAMES: Readonly<Record<string, string>> = {
	claude: "Claude",
	codex: "Codex",
	antigravity: "Antigravity",
	grok: "Grok",
	gemini: "Gemini",
	qwen: "Qwen",
	opencode: "OpenCode",
	openclaude: "OpenClaude",
	kilo: "Kilo",
	pi: "Pi",
};

export type SignedOutTranslate = (
	key: string,
	vars?: Record<string, string>,
) => string;

function validEpochMs(value: unknown): number | null {
	return typeof value === "number" && Number.isSafeInteger(value) && value > 0
		? value
		: null;
}

export function parseSignedOutObservation(
	value: unknown,
): SignedOutObservation | null {
	return typeof value === "string" && OBSERVATIONS.has(value)
		? (value as SignedOutObservation)
		: null;
}

/** Parses a signed-out payload from either camelCase (`provider_recovery.get`,
 * `LoginUsageV1`) or snake_case (`dure-hub-protocol`) wire shapes. */
export function parseSignedOutDetail(value: unknown): SignedOutDetail | null {
	if (!value || typeof value !== "object") return null;
	const record = value as Record<string, unknown>;
	const sinceMs = validEpochMs(record.sinceMs ?? record.since_ms);
	const lastSeen = parseSignedOutObservation(
		record.lastSeen ?? record.last_seen,
	);
	if (sinceMs === null && lastSeen === null) return null;
	return { sinceMs, lastSeen };
}

/** Fallback mapping from a usage check failure code when reading from an
 * older backend or snapshot that does not carry `signedOut`. */
export function signedOutFromCheckError(
	error: string | null | undefined,
	checkedAtMs: number | null | undefined,
): SignedOutDetail | null {
	if (!error) return null;
	const lastSeen = CHECK_ERROR_OBSERVATION[error] ?? null;
	if (!lastSeen) return null;
	return { sinceMs: validEpochMs(checkedAtMs), lastSeen };
}

/** Merges multiple signed-out observations for the same stretch, keeping the
 * earliest known timestamp and the most direct observation. */
export function mergeSignedOutDetails(
	...details: readonly (SignedOutDetail | null | undefined)[]
): SignedOutDetail | null {
	let sinceMs: number | null = null;
	let lastSeen: SignedOutObservation | null = null;
	for (const detail of details) {
		if (!detail) continue;
		if (detail.sinceMs !== null) {
			sinceMs = sinceMs === null ? detail.sinceMs : Math.min(sinceMs, detail.sinceMs);
		}
		if (
			detail.lastSeen !== null &&
			(lastSeen === null ||
				OBSERVATION_PRIORITY[detail.lastSeen] >= OBSERVATION_PRIORITY[lastSeen])
		) {
			lastSeen = detail.lastSeen;
		}
	}
	if (sinceMs === null && lastSeen === null) return null;
	return { sinceMs, lastSeen };
}

/** Returns whether a signed-out detail carries a timestamp or observation. */
export function hasSignedOutContext(
	detail: SignedOutDetail | null | undefined,
): boolean {
	return detail != null && (detail.sinceMs !== null || detail.lastSeen !== null);
}

/** Maps a provider ID or already-formatted display label to the display name
 * used in signed-out sentences. */
export function signedOutProviderName(
	provider: string | null | undefined,
	translate: SignedOutTranslate,
): string {
	const trimmed = provider?.trim();
	if (!trimmed) return translate("agents.status.signedOut.providerFallback");
	return PROVIDER_DISPLAY_NAMES[trimmed.toLowerCase()] ?? trimmed;
}

/** Formats the time an account became signed out: clock time alone when on
 * the same local day as `nowMs`, otherwise short date + time. */
export function formatSignedOutTime(
	sinceMs: number,
	locale: string,
	nowMs: number = Date.now(),
): string {
	const at = new Date(sinceMs);
	const now = new Date(nowMs);
	const sameYear = at.getFullYear() === now.getFullYear();
	const sameDay =
		sameYear &&
		at.getMonth() === now.getMonth() &&
		at.getDate() === now.getDate();
	const options: Intl.DateTimeFormatOptions = sameDay
		? { hour: "numeric", minute: "2-digit" }
		: sameYear
			? { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" }
			: {
					year: "numeric",
					month: "short",
					day: "numeric",
					hour: "numeric",
					minute: "2-digit",
				};
	return new Intl.DateTimeFormat(locale, options).format(at);
}

/**
 * Formats a signed-out account status line, e.g.:
 * - "Signed out since 10:41 PM. Claude refused the sign-in."
 * - "Signed out since 10:41 PM."
 * - "Signed out. No sign-in stored."
 * - "Signed out"
 */
export function formatSignedOutDetail(
	detail: SignedOutDetail | null | undefined,
	{
		provider,
		locale,
		nowMs = Date.now(),
		translate,
	}: {
		provider?: string | null;
		locale: string;
		nowMs?: number;
		translate: SignedOutTranslate;
	},
): string {
	const sinceMs = detail?.sinceMs ?? null;
	const lastSeen = detail?.lastSeen ?? null;
	const time =
		sinceMs !== null ? formatSignedOutTime(sinceMs, locale, nowMs) : null;
	const observation =
		lastSeen !== null
			? translate(OBSERVATION_COPY_KEY[lastSeen], {
					provider: signedOutProviderName(provider, translate),
				})
			: null;
	if (time && observation) {
		return translate("agents.status.signedOutSinceDetail", {
			time,
			detail: observation,
		});
	}
	if (time) {
		return translate("agents.status.signedOutSince", { time });
	}
	if (observation) {
		return translate("agents.status.signedOutDetail", {
			detail: observation,
		});
	}
	return translate("agents.status.signedOut");
}

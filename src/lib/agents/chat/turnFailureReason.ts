/** The shared turn-failure vocabulary (dure_app::AgentTurnFailureReasonV1),
 * carried by every provider bridge as the `turn_failed` lifecycle detail.
 * Parsed once here; every surface keys copy and recovery on the parsed
 * reason and never on prose or on a generic failure token — the composer
 * once inferred "sign in again" from provider_failed and was removed twice
 * for guessing. */

export type TurnFailureReason =
	| "usage_limit"
	| "rate_limit"
	| "authentication_failed"
	| "context_window_exceeded"
	| "provider_error"
	| "runtime_replaced";

const REASONS: ReadonlySet<string> = new Set<TurnFailureReason>([
	"usage_limit",
	"rate_limit",
	"authentication_failed",
	"context_window_exceeded",
	"provider_error",
	"runtime_replaced",
]);

export function parseTurnFailureReason(
	detail: string | null | undefined,
): TurnFailureReason | undefined {
	return detail !== null && detail !== undefined && REASONS.has(detail)
		? (detail as TurnFailureReason)
		: undefined;
}

/** What the provider itself reported for a failed turn. The backend
 * records its class and the failed request's HTTP status as the turn's
 * cause evidence, and its words as the turn's provider error row; any part
 * can be missing. Only presentation reads it: recovery keys on the reason. */
export interface TurnFailureCause {
	readonly error: string | null;
	readonly status: number | null;
	readonly words: string | null;
	/** The Claude Code version the provider required when it refused the
	 * model for the runtime this Dure includes. */
	readonly requiredRuntimeVersion: string | null;
}

export type TurnFailureRecovery =
	| "switch_account"
	| "sign_in"
	| "choose_model"
	| "check_updates";

/** How a failed turn reads: Dure's sentence first (an i18n key), the
 * provider's own words beneath it, and the recoveries it justifies. */
export interface TurnFailurePresentation {
	readonly copy: string;
	readonly detail: string | null;
	readonly recoveries: readonly TurnFailureRecovery[];
}

type FailureCopy = Omit<TurnFailurePresentation, "detail">;

/** i18n keys use lowerCamel segments: snake_case segments fall out of the
 * semantic-ID pattern and would bypass the catalogs. Only credential-class
 * reasons offer recoveries by themselves. */
const REASON_COPY: Readonly<Record<TurnFailureReason, FailureCopy>> = {
	usage_limit: {
		copy: "agents.chat.turnFailure.usageLimit",
		recoveries: ["switch_account"],
	},
	rate_limit: {
		copy: "agents.chat.turnFailure.rateLimit",
		recoveries: ["switch_account"],
	},
	authentication_failed: {
		copy: "agents.chat.turnFailure.authenticationFailed",
		recoveries: ["sign_in", "switch_account"],
	},
	context_window_exceeded: {
		copy: "agents.chat.turnFailure.contextWindowExceeded",
		recoveries: [],
	},
	provider_error: {
		copy: "agents.chat.turnFailure.providerError",
		recoveries: [],
	},
	runtime_replaced: {
		copy: "agents.chat.turnFailure.runtimeReplaced",
		recoveries: [],
	},
};

/** What a provider's own cause says about a generic provider error, first
 * match wins. A model refused for the runtime this Dure includes is Dure's to
 * fix, whatever else the provider said. Then the provider's class leads; the
 * HTTP status covers a class it left as `unknown`. A server error with no
 * status never got a response. */
const PROVIDER_ERROR_CAUSES: readonly (FailureCopy & {
	readonly matches: (cause: TurnFailureCause) => boolean;
})[] = [
	{
		matches: ({ requiredRuntimeVersion }) => requiredRuntimeVersion !== null,
		copy: "agents.chat.turnFailure.runtimeOutdated",
		recoveries: ["choose_model", "check_updates"],
	},
	{
		matches: ({ error, status }) =>
			error === "model_not_found" || status === 404,
		copy: "agents.chat.turnFailure.modelUnavailable",
		recoveries: ["choose_model"],
	},
	{
		matches: ({ error, status }) =>
			error === "invalid_request" || status === 400,
		copy: "agents.chat.turnFailure.requestRejected",
		recoveries: ["choose_model"],
	},
	{
		matches: ({ error, status }) => error === "server_error" && status === null,
		copy: "agents.chat.turnFailure.connectionLost",
		recoveries: [],
	},
	{
		matches: ({ error, status }) =>
			error === "server_error" ||
			error === "overloaded" ||
			(status ?? 0) >= 500,
		copy: "agents.chat.turnFailure.providerUnavailable",
		recoveries: [],
	},
];

/** The provider's words, led by the HTTP status when they don't give it. */
function causeDetail(cause: TurnFailureCause | undefined): string | null {
	if (!cause) return null;
	const { status, words } = cause;
	if (status === null || words?.includes(String(status))) return words;
	return words ? `HTTP ${status} · ${words}` : `HTTP ${status}`;
}

export function presentTurnFailure(
	reason: TurnFailureReason,
	cause?: TurnFailureCause,
): TurnFailurePresentation {
	const refined =
		reason === "provider_error" && cause
			? PROVIDER_ERROR_CAUSES.find((rule) => rule.matches(cause))
			: undefined;
	const { copy, recoveries } = refined ?? REASON_COPY[reason];
	return { copy, detail: causeDetail(cause), recoveries };
}

/** Store-derived current failure, independent of the displayed row window. */
export interface AgentTimelineFailureV1 {
	readonly itemId: string;
	readonly createdAtMs: number;
	readonly reason: TurnFailureReason;
	readonly userInput: string | null;
}

/** When a turn continues after its limit resets, as the person reads a
 * clock: the time alone today, with the weekday on any other day. */
export function continuationTimeLabel(
	atMs: number,
	language: string,
	nowMs: number = Date.now(),
): string {
	const at = new Date(atMs);
	const time = new Intl.DateTimeFormat(language, {
		hour: "numeric",
		minute: "2-digit",
	}).format(at);
	if (at.toDateString() === new Date(nowMs).toDateString()) return time;
	const weekday = new Intl.DateTimeFormat(language, { weekday: "short" }).format(at);
	return `${weekday} ${time}`;
}

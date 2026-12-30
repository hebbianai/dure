import { dayAndClockIn } from "@/lib/ui/clockMoment";
import type { ModelGroups } from "@/lib/usage/registeredLoginUsage";

/** The shared turn-failure vocabulary (dure_app::AgentTurnFailureReasonV1),
 * carried by every provider bridge as the `turn_failed` lifecycle detail.
 * Parsed once here; every surface keys copy and recovery on the parsed
 * reason and never on prose or on a generic failure token — the composer
 * once inferred "sign in again" from provider_failed and was removed twice
 * for guessing. */

export type TurnFailureReason = keyof typeof REASON_COPY;

/** Whether the account's own limit stopped the turn, as the backend's
 * `account_recovery_cause` reads it. */
export function stoppedAtLimit(reason: TurnFailureReason | undefined): boolean {
	return reason === "usage_limit" || reason === "rate_limit";
}

export function parseTurnFailureReason(
	detail: string | null | undefined,
): TurnFailureReason | undefined {
	return TURN_FAILURE_REASONS.find((reason) => reason === detail);
}

/** Provider text stays verbatim. Dure's own detail is a catalog key until
 * the desktop or phone draws the row in its language. */
export type TurnFailureDetail = string | {
	readonly key: string;
	readonly vars?: Record<string, string>;
};

/** What the provider itself reported for a failed turn. The backend
 * records its class and the failed request's HTTP status as the turn's
 * cause evidence, and its words as the turn's provider error row; any part
 * can be missing. Only presentation reads it: recovery keys on the reason. */
export interface TurnFailureCause {
	readonly error: string | null;
	readonly status: number | null;
	readonly words: TurnFailureDetail | null;
	/** The Claude Code version the provider required when it refused the
	 * model for the runtime this Dure includes. */
	readonly requiredRuntimeVersion: string | null;
	/** Its provider never answered: the agent may have the turn's message
	 * (`turnFailureCause`). */
	readonly unconfirmed?: true;
}

/** What a person can do about a failed turn. A surface offers the ones it
 * can perform and leaves the others out. */
export type TurnFailureRecovery =
	| "switch_account"
	| "sign_in"
	| "choose_model"
	| "check_updates"
	/** Publish an environment on Codex's own page. */
	| "set_up_environment"
	/** Send the failed turn's message again: the cause may pass by itself. */
	| "retry"
	/** Send a message that nobody confirmed again, as a new one: it waited in
	 * the queue, and its turn ended without an answer. */
	| "send_again"
	/** Tell the agent to go on from where it stopped (#4550), offered only
	 * where nothing else can be pressed. */
	| "go_on";

/** How a failed turn reads: Dure's sentence first (an i18n key), the
 * provider's own words beneath it, and the recoveries it justifies. */
export interface TurnFailurePresentation {
	readonly copy: string;
	/** What the sentence names. */
	readonly vars?: Record<string, string>;
	readonly detail: TurnFailureDetail | null;
	/** The provider's own words, where Dure's took their place in `detail`. */
	readonly said?: TurnFailureDetail;
	/** A limit stopped the turn: it waits for the person's choice, so it takes
	 * the colour of what needs them, and red stays with real failures. */
	readonly atLimit?: true;
	/** Nobody knows whether the agent has the turn's message (#4817): nothing
	 * failed for certain, so it has no failure's colour. */
	readonly unconfirmed?: true;
	readonly recoveries: readonly TurnFailureRecovery[];
	/** What it says instead of `copy` while Dure goes on by itself after a
	 * fault that passes (#4529): that isn't the end of the turn (an i18n key). */
	readonly passing?: string;
	/** The step only the person can do that a cloud start waits for, as the
	 * question that leads in place of `copy` and `detail` (an i18n key). */
	readonly asks?: string;
}

type FailureCopy = Omit<TurnFailurePresentation, "detail"> & {
	/** The sentence in a list row's few words (an i18n key). */
	readonly row: string;
};

/** What a cloud needs of the person first, by the sentence that says so
 * (`cloudTurnFailure`). */
const CLOUD_STEPS: Readonly<Record<string, Pick<TurnFailurePresentation, "asks" | "recoveries">>> = {
	"work.cloud.signIn": {
		asks: "agents.chat.cloudStep.signIn",
		recoveries: ["sign_in", "switch_account", "retry"],
	},
	"work.cloud.publish": {
		asks: "agents.chat.cloudStep.environment",
		recoveries: ["set_up_environment", "retry"],
	},
};

/** i18n keys use lowerCamel segments: snake_case segments fall out of the
 * semantic-ID pattern and would bypass the catalogs. Only credential-class
 * reasons offer recoveries by themselves. */
const REASON_COPY = {
	usage_limit: {
		copy: "agents.chat.turnFailure.usageLimit",
		row: "work.conversations.failed.usageLimit",
		atLimit: true,
		recoveries: ["switch_account"],
	},
	rate_limit: {
		copy: "agents.chat.turnFailure.rateLimit",
		row: "work.conversations.failed.rateLimit",
		atLimit: true,
		recoveries: ["switch_account"],
	},
	authentication_failed: {
		copy: "agents.chat.turnFailure.authenticationFailed",
		row: "work.conversations.failed.signIn",
		recoveries: ["sign_in", "switch_account"],
	},
	context_window_exceeded: {
		copy: "agents.chat.turnFailure.contextWindowExceeded",
		row: "work.conversations.failed.tooLong",
		recoveries: [],
	},
	provider_error: {
		copy: "agents.chat.turnFailure.providerError",
		row: "agents.chat.lifecycle.turn_failed",
		recoveries: [],
	},
	runtime_replaced: {
		copy: "agents.chat.turnFailure.runtimeReplaced",
		row: "work.conversations.failed.replaced",
		recoveries: [],
	},
} satisfies Record<string, FailureCopy>;

export const TURN_FAILURE_REASONS = Object.keys(REASON_COPY) as readonly TurnFailureReason[];

/** Only codes for Dure's own sentences have translations. For older rows
 * and codes a newer backend added, keep the message as written. */
export function cloudTurnFailure(code?: string | null, message?: string | null) {
	const vars = { name: "Codex Cloud", provider: "Codex", version: "0.179.0" };
	switch (code) {
		case "cloud_cli_missing":
			return { key: "work.cloud.install", vars };
		case "cloud_cli_old":
			return { key: "work.cloud.update", vars };
		case "cloud_sign_in":
			return { key: "work.cloud.signIn", vars };
		case "cloud_environment_unavailable":
			return { key: "work.cloud.publish", vars };
		case "cloud_start_refused":
			return message ? { key: "work.cloud.startRefusedWithMessage", vars: { message } } : { key: "work.cloud.startRefused" };
		case "cloud_turn_failed":
			return { key: "agents.chat.cloudContactLost.check" };
		case "cloud_not_resumable":
			return { key: "work.cloud.notResumable", vars };
		case "cloud_task_limit":
			return { key: "work.cloud.taskLimit" };
		case "cloud_usage_limit":
			return { key: REASON_COPY.usage_limit.copy };
		case "cloud_rate_limit":
			return { key: REASON_COPY.rate_limit.copy };
	}
}

export function turnErrorDetail(
	{ code, message }: { code?: string | null; message: string },
): TurnFailureDetail {
	return cloudTurnFailure(code, message) ?? message;
}

/** What a provider's own cause says about a generic provider error, first
 * match wins. A model refused for the runtime this Dure includes is Dure's to
 * fix, whatever else the provider said. Then the provider's class leads; the
 * HTTP status covers a class it left as `unknown`. A server error with no
 * status never got a response. */
const PROVIDER_ERROR_CAUSES: readonly (FailureCopy & {
	readonly matches: (cause: TurnFailureCause) => boolean;
})[] = [
	{
		matches: ({ unconfirmed }) => unconfirmed === true,
		copy: "work.conversations.deliveryUnconfirmed",
		row: "work.conversations.deliveryUnconfirmed",
		unconfirmed: true,
		recoveries: [],
	},
	{
		matches: ({ requiredRuntimeVersion }) => requiredRuntimeVersion !== null,
		copy: "agents.chat.turnFailure.runtimeOutdated",
		row: "work.conversations.failed.update",
		recoveries: ["choose_model", "check_updates"],
	},
	{
		matches: ({ error, status }) =>
			error === "model_not_found" || status === 404,
		copy: "agents.chat.turnFailure.modelUnavailable",
		row: "work.conversations.failed.noModel",
		recoveries: ["choose_model"],
	},
	{
		matches: ({ error, status }) =>
			error === "invalid_request" || status === 400,
		copy: "agents.chat.turnFailure.requestRejected",
		row: "work.conversations.failed.refused",
		recoveries: ["choose_model"],
	},
	{
		matches: ({ error, status }) => (error === "server_error" && status === null) || status === 408,
		copy: "agents.chat.turnFailure.connectionLost",
		row: "work.conversations.failed.connection",
		passing: "agents.recovery.fault.connectionLost",
		recoveries: ["retry"],
	},
	{
		matches: ({ error, status }) => error === "overloaded" || status === 529,
		copy: "agents.chat.turnFailure.providerUnavailable",
		row: "work.conversations.failed.unavailable",
		passing: "agents.recovery.fault.overloaded",
		recoveries: ["retry"],
	},
	{
		matches: ({ error, status }) =>
			error === "server_error" || (status ?? 0) >= 500,
		copy: "agents.chat.turnFailure.providerUnavailable",
		row: "work.conversations.failed.unavailable",
		passing: "agents.recovery.fault.serverError",
		recoveries: ["retry"],
	},
];

/** The provider says the quota of the model that ran is used up, and nothing
 * of its others (dure_app::AGENT_MODEL_QUOTA_CAUSE_V1). */
const MODEL_QUOTA_CAUSE = "model_quota_exhausted";
const THIS_MODEL_LIMIT: FailureCopy = {
	...REASON_COPY.usage_limit,
	copy: "agents.chat.turnFailure.thisModelLimit",
	row: "work.conversations.failed.modelLimit",
};

/** Every sentence and short label the two clients need to translate. */
export function turnFailureCopyKeys(): string[] {
	return [...Object.values(REASON_COPY), ...PROVIDER_ERROR_CAUSES, THIS_MODEL_LIMIT]
		.flatMap(({ copy, row }) => [copy, row]);
}

/** Whether the provider reported the limit as the one of the model that ran. */
export function limitedThisModelOnly(failure: {
	readonly reason: TurnFailureReason;
	readonly cause?: TurnFailureCause;
}): boolean {
	return failure.reason === "usage_limit" && failure.cause?.error === MODEL_QUOTA_CAUSE;
}

function causeDetail(
	cause: TurnFailureCause | undefined,
	reason: TurnFailureReason,
	copy: string,
): TurnFailureDetail | null {
	if (!cause) return null;
	const { status, words } = cause;
	// A cloud limit already reads as the failure's leading sentence.
	if (words && typeof words !== "string") return words.key === copy ? null : words;
	// Lead the provider's words with the status if missing. For a usage
	// limit the sentence says why the turn was refused, so the status adds nothing.
	if (reason === "usage_limit" || status === null || words?.includes(String(status))) return words;
	return words ? `HTTP ${status} · ${words}` : `HTTP ${status}`;
}

function failureCopy(reason: TurnFailureReason, cause?: TurnFailureCause): FailureCopy {
	const refined =
		reason === "provider_error" && cause
			? PROVIDER_ERROR_CAUSES.find((rule) => rule.matches(cause))
			: limitedThisModelOnly({ reason, cause })
				? THIS_MODEL_LIMIT
				: undefined;
	return refined ?? REASON_COPY[reason];
}

/** Why a turn failed in a list row's few words (an i18n key). */
export function turnFailureRowCopy(reason: TurnFailureReason, cause?: TurnFailureCause): string {
	return failureCopy(reason, cause).row;
}

export function presentTurnFailure(
	reason: TurnFailureReason,
	cause?: TurnFailureCause,
): TurnFailurePresentation {
	const { copy, atLimit, unconfirmed, passing, recoveries } = failureCopy(reason, cause);
	const words = cause?.words;
	return {
		copy,
		detail: causeDetail(cause, reason, copy),
		...(atLimit && { atLimit }),
		...(unconfirmed && { unconfirmed }),
		...(passing && { passing }),
		recoveries,
		...(words && typeof words !== "string" ? CLOUD_STEPS[words.key] : undefined),
	};
}

/** The limit that stopped a turn, as Dure knows it: `model` for one model's
 * own, where another model goes on with the same account (#4493), and when it
 * resets. */
export interface FailureLimit {
	readonly model?: string;
	/** `model` names a group of models, one of these (#4621). */
	readonly groups?: ModelGroups;
	readonly resetsAtMs?: number;
}

/** When a limit resets, as the desktop's card and the phone's say it. */
export const limitResets = (resetsAtMs: number, language: string, nowMs: number) => ({
	key: "agents.chat.turnFailure.resets",
	vars: { time: dayAndClockIn(language, resetsAtMs, nowMs) },
});

/** A turn that `limit` stopped, as its sentence, when it resets in the
 * reader's language, and its ways on. */
export function stoppedByLimit(
	failure: TurnFailurePresentation,
	limit: FailureLimit,
	language: string,
	nowMs: number = Date.now(),
): TurnFailurePresentation {
	const { model, groups, resetsAtMs } = limit;
	return {
		...failure,
		...(model === undefined
			? // The provider spoke of the model that ran: a reset says no more (#1925).
				failure.copy !== THIS_MODEL_LIMIT.copy && { copy: REASON_COPY.usage_limit.copy }
			: {
					copy: groups ? "agents.chat.turnFailure.groupLimit" : "agents.chat.turnFailure.modelLimit",
					vars: { model },
					// With every other group used up too, no other model goes on.
					...((!groups || groups.withRoom.some((group) => group !== model)) && {
						recoveries: [...failure.recoveries, "choose_model" as const],
					}),
				}),
		...(resetsAtMs !== undefined && {
			detail: limitResets(resetsAtMs, language, nowMs),
			...(failure.detail && { said: failure.detail }),
		}),
	};
}

/** The login a failed turn ran on, as its backend says it: the agent may run
 * on another by now. */
export interface FailedTurnLogin {
	readonly provider: string;
	/** None for the provider's own default login. */
	readonly credentialId?: string;
}

/** Store-derived current failure, independent of the displayed row window. */
export interface AgentTimelineFailureV1 {
	readonly itemId: string;
	readonly createdAtMs: number;
	readonly reason: TurnFailureReason;
	readonly userInput: string | null;
	/** Absent for a failure no account answers, and from an older backend. */
	readonly login?: FailedTurnLogin;
}

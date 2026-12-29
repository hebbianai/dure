import { asRecord as record } from "@/lib/payloadGuards";
import { parseTurnFailureReason, type TurnFailureCause, type TurnFailureReason } from "./turnFailureReason";

/** The same structured facts on the desktop activity feed and phone catalog. */
export interface TurnFailureRecord {
	readonly reason: string;
	readonly error?: string;
	readonly status?: number;
	readonly requiredRuntimeVersion?: string;
}

/** Why a turn failed: Dure's reason, and what the provider reported of it
 * where the backend knows that. Its words never come this way. */
export interface ReportedTurnFailure {
	reason: TurnFailureReason;
	cause?: TurnFailureCause;
}

/** A closed value a `wait` may carry: its kind, code or check. */
const WAIT_TOKEN = /^[a-z0-9_]{1,128}$/;
const VERSION = /^[A-Za-z0-9.+-]{1,64}$/;

export function activityToken(value: unknown): value is string {
	return typeof value === "string" && WAIT_TOKEN.test(value);
}

/** A record's `turnFailure`, read as leniently: a reason this app has no
 * words for is a failure whose reason nobody knows. */
export function parseTurnFailureRecord(value: unknown): ReportedTurnFailure | undefined {
	const failure = record(value);
	const reason = typeof failure?.reason === "string" ? parseTurnFailureReason(failure.reason) : undefined;
	if (!failure || !reason) return undefined;
	const error = activityToken(failure.error) ? failure.error : null;
	const status = Number.isSafeInteger(failure.status) ? (failure.status as number) : null;
	const version = failure.requiredRuntimeVersion;
	const requiredRuntimeVersion = typeof version === "string" && VERSION.test(version) ? version : null;
	return error === null && status === null && requiredRuntimeVersion === null
		? { reason }
		: { reason, cause: { error, status, words: null, requiredRuntimeVersion } };
}

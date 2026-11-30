// The submission state machine both feedback dialogs share. FeedbackDialog
// and ErrorReportDialog post through the same `submitFeedback`, so they wait
// out the same rate limit, refuse the same unretryable rejections and say the
// same thing about each failure. useFeedbackSubmission holds the state and
// the countdown clock; this module decides what that state means.
import { t } from "@/lib/i18n";
import {
	FeedbackSubmitError,
	type FeedbackSubmitFailureKind,
} from "@/lib/ipc/feedback";
import { errorMessage } from "@/lib/payloadGuards";

interface FailedSend {
	readonly kind: "failed";
	readonly error: FeedbackSubmitError;
	/** Set when a rate limit named its delay: the moment the intake takes
	 *  another send from this sender. */
	readonly retryAtMs?: number;
}

export type FeedbackSendStatus =
	| { readonly kind: "idle" }
	| { readonly kind: "sending" }
	| { readonly kind: "sent"; readonly reference: string }
	| FailedSend;

const IDLE: FeedbackSendStatus = { kind: "idle" };

/** Whether the dialog's draft can change the field a 413 named, so that
 *  rejection does not end the report. */
export type FixableRejection = (field: string | undefined) => boolean;

const NOTHING_FIXABLE: FixableRejection = () => false;

/** The outcome of a send that threw. Anything that is not already a typed
 *  failure is a transport error, and a rate limit that names its delay
 *  becomes a deadline measured from when the answer arrived. */
export function failedFeedbackSend(
	error: unknown,
	receivedAtMs: number,
): FeedbackSendStatus {
	const failure =
		error instanceof FeedbackSubmitError
			? error
			: new FeedbackSubmitError("network", errorMessage(error));
	return {
		kind: "failed",
		error: failure,
		retryAtMs:
			failure.kind === "rate_limited" && failure.retryAfterSeconds !== undefined
				? receivedAtMs + failure.retryAfterSeconds * 1000
				: undefined,
	};
}

/** What a draft edit leaves of the last outcome. An edit makes the next Send
 *  a different payload, so a verdict on the old one no longer describes it:
 *  a 413 naming `contact` is fixed exactly by shortening it. A send in flight
 *  owns the status until it settles, and a rate limit applies to the sender,
 *  not the draft, so editing never clears its deadline. */
export function feedbackSendStatusAfterEdit(
	status: FeedbackSendStatus,
): FeedbackSendStatus {
	const settled =
		status.kind === "sent" ||
		(status.kind === "failed" && status.error.kind !== "rate_limited");
	return settled ? IDLE : status;
}

export interface FeedbackSendView {
	readonly sending: boolean;
	/** The intake's reference once it accepted the report. */
	readonly sentReference: string | null;
	/** Whole seconds before a rate-limited sender may send again; 0 when
	 *  nothing is pending. */
	readonly retrySeconds: number;
	/** The wire field a 413 rejection named, if any. */
	readonly rejectedField: string | undefined;
	/** False while a send is in flight, while a rate limit runs, once the
	 *  report was accepted, and after a rejection the draft cannot fix. */
	readonly canSend: boolean;
	readonly sendLabel: string;
	/** What to tell the person about the last failure; null when none. */
	readonly failureMessage: string | null;
}

const FAILURE_COPY: Record<
	FeedbackSubmitFailureKind,
	(failure: FailedSend, retrySeconds: number) => string
> = {
	rejected: ({ error }) =>
		t("feedback.dialog.error.rejected", { message: error.message }),
	rate_limited: ({ retryAtMs }, retrySeconds) =>
		retrySeconds > 0
			? t("feedback.dialog.error.rateLimitedWait", { seconds: retrySeconds })
			: retryAtMs !== undefined
				? t("feedback.dialog.error.rateLimitedReady")
				: t("feedback.dialog.error.rateLimited"),
	temporary: () => t("feedback.dialog.error.temporary"),
	network: () => t("feedback.dialog.error.network"),
};

function sendLabel(status: FeedbackSendStatus, unretryable: boolean): string {
	switch (status.kind) {
		case "sent":
			return t("feedback.dialog.sent");
		case "sending":
			return t("feedback.dialog.sending");
		case "failed":
			return unretryable
				? t("feedback.dialog.send")
				: t("feedback.dialog.retry");
		case "idle":
			return t("feedback.dialog.send");
	}
}

export function describeFeedbackSend(
	status: FeedbackSendStatus,
	nowMs: number,
	isFixableRejection: FixableRejection = NOTHING_FIXABLE,
): FeedbackSendView {
	const failure = status.kind === "failed" ? status : null;
	const retrySeconds =
		failure?.retryAtMs === undefined
			? 0
			: Math.max(0, Math.ceil((failure.retryAtMs - nowMs) / 1000));
	const rejected = failure?.error.kind === "rejected";
	const rejectedField = rejected ? failure?.error.field : undefined;
	// The intake documents 400/413 as unretryable: it will never accept this
	// exact payload. A Retry there re-posts it byte for byte and spends one
	// of the device's five hourly submissions on a request already known to
	// fail, unless the draft can change the field the rejection named.
	const unretryable = rejected && !isFixableRejection(rejectedField);
	return {
		sending: status.kind === "sending",
		sentReference: status.kind === "sent" ? status.reference : null,
		retrySeconds,
		rejectedField,
		canSend:
			status.kind !== "sending" &&
			status.kind !== "sent" &&
			retrySeconds === 0 &&
			!unretryable,
		sendLabel: sendLabel(status, unretryable),
		failureMessage: failure
			? FAILURE_COPY[failure.error.kind](failure, retrySeconds)
			: null,
	};
}

import { useEffect, useState } from "react";
import type { FeedbackEnvelope } from "@/lib/feedback/envelope";
import {
	describeFeedbackSend,
	type FeedbackSendStatus,
	type FixableRejection,
	failedFeedbackSend,
	feedbackSendStatusAfterEdit,
} from "@/lib/feedback/feedbackSubmission";
import { submitFeedback } from "@/lib/ipc/feedback";

/**
 * One feedback submission: posts envelopes through `submitFeedback`, keeps
 * the outcome, and ticks the rate-limit countdown while the dialog is open.
 * FeedbackDialog and ErrorReportDialog both send through this, so a crash
 * report waits out the same server delay a feedback report does
 * (feedbackSubmission.ts decides what each outcome means).
 */
export function useFeedbackSubmission({
	open,
	isFixableRejection,
}: {
	/** Whether the dialog is showing; a closed dialog does not tick. */
	open: boolean;
	/** Rejections the dialog's draft can fix; none when omitted. */
	isFixableRejection?: FixableRejection;
}) {
	const [status, setStatus] = useState<FeedbackSendStatus>({ kind: "idle" });
	const [now, setNow] = useState(Date.now);
	const view = describeFeedbackSend(status, now, isFixableRejection);
	const waitingToRetry = view.retrySeconds > 0;
	useEffect(() => {
		if (!open || !waitingToRetry) return;
		// Recompute from the deadline so sleep and throttled WebViews do not
		// extend the server's delay by counting only delivered timer ticks.
		const timer = window.setInterval(() => setNow(Date.now()), 1000);
		return () => window.clearInterval(timer);
	}, [open, waitingToRetry]);

	/** Posts `envelope` unless the current outcome refuses another send.
	 *  Resolves true once the intake accepted it. */
	async function send(envelope: FeedbackEnvelope): Promise<boolean> {
		if (!view.canSend) return false;
		setStatus({ kind: "sending" });
		try {
			const { reference } = await submitFeedback(envelope);
			setStatus({ kind: "sent", reference });
			return true;
		} catch (error) {
			const receivedAt = Date.now();
			setNow(receivedAt);
			setStatus(failedFeedbackSend(error, receivedAt));
			return false;
		}
	}

	/** Call on every draft edit; see feedbackSendStatusAfterEdit. */
	const draftChanged = () => setStatus(feedbackSendStatusAfterEdit);

	return { ...view, send, draftChanged };
}

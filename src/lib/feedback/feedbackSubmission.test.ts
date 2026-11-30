import { beforeEach, describe, expect, it } from "vitest";
import {
	describeFeedbackSend,
	type FeedbackSendStatus,
	failedFeedbackSend,
	feedbackSendStatusAfterEdit,
} from "@/lib/feedback/feedbackSubmission";
import { setLang } from "@/lib/i18n";
import { FeedbackSubmitError } from "@/lib/ipc/feedback";

const RECEIVED_AT = 1_000_000;

function rateLimited(retryAfterSeconds?: number): FeedbackSendStatus {
	return failedFeedbackSend(
		new FeedbackSubmitError(
			"rate_limited",
			"feedback rate limited",
			undefined,
			retryAfterSeconds,
		),
		RECEIVED_AT,
	);
}

function rejected(field?: string): FeedbackSendStatus {
	return failedFeedbackSend(
		new FeedbackSubmitError("rejected", "feedback rejected: too large", field),
		RECEIVED_AT,
	);
}

beforeEach(() => {
	setLang("en");
});

describe("failedFeedbackSend", () => {
	it("records anything that is not a typed failure as a network failure", () => {
		const status = failedFeedbackSend(new Error("socket closed"), RECEIVED_AT);
		expect(status.kind).toBe("failed");
		if (status.kind !== "failed") return;
		expect(status.error).toBeInstanceOf(FeedbackSubmitError);
		expect(status.error.kind).toBe("network");
		expect(status.error.message).toBe("socket closed");
		expect(status.retryAtMs).toBeUndefined();
	});

	it("turns a rate limit's delay into a deadline from when the answer arrived", () => {
		const status = rateLimited(730);
		expect(status).toMatchObject({ retryAtMs: RECEIVED_AT + 730_000 });
	});

	it("sets no deadline when the rate limit named no delay", () => {
		expect(rateLimited()).toMatchObject({ retryAtMs: undefined });
	});
});

describe("describeFeedbackSend", () => {
	it("offers Send before anything happened", () => {
		const view = describeFeedbackSend({ kind: "idle" }, RECEIVED_AT);
		expect(view).toEqual({
			sending: false,
			sentReference: null,
			retrySeconds: 0,
			rejectedField: undefined,
			canSend: true,
			sendLabel: "Send",
			failureMessage: null,
		});
	});

	it("refuses a second send while one is in flight", () => {
		const view = describeFeedbackSend({ kind: "sending" }, RECEIVED_AT);
		expect(view.sending).toBe(true);
		expect(view.canSend).toBe(false);
		expect(view.sendLabel).toBe("Sending…");
	});

	it("stops offering Send once the intake accepted the report", () => {
		const view = describeFeedbackSend(
			{ kind: "sent", reference: "f-8K2QP" },
			RECEIVED_AT,
		);
		expect(view.sentReference).toBe("f-8K2QP");
		expect(view.canSend).toBe(false);
		expect(view.sendLabel).toBe("Sent");
	});

	it("counts a rate limit down from its deadline and allows Retry only when it passes", () => {
		const status = rateLimited(730);

		const atArrival = describeFeedbackSend(status, RECEIVED_AT);
		expect(atArrival.retrySeconds).toBe(730);
		expect(atArrival.canSend).toBe(false);
		expect(atArrival.sendLabel).toBe("Retry");
		expect(atArrival.failureMessage).toMatch(/retry in 730 seconds/);

		// Partial seconds round up, so the copy never says 0 while Send is
		// still refused.
		const lastMoment = describeFeedbackSend(status, RECEIVED_AT + 729_001);
		expect(lastMoment.retrySeconds).toBe(1);
		expect(lastMoment.canSend).toBe(false);

		// A WebView that slept past the deadline is ready on its next tick.
		const afterSleep = describeFeedbackSend(status, RECEIVED_AT + 790_000);
		expect(afterSleep.retrySeconds).toBe(0);
		expect(afterSleep.canSend).toBe(true);
		expect(afterSleep.failureMessage).toMatch(/can retry now/);
	});

	it("allows Retry at once with the generic copy when the rate limit named no delay", () => {
		const view = describeFeedbackSend(rateLimited(), RECEIVED_AT);
		expect(view.canSend).toBe(true);
		expect(view.sendLabel).toBe("Retry");
		expect(view.failureMessage).toBe(
			"Too many reports from this device recently. Try again in a bit.",
		);
	});

	it("does not offer Retry after a rejection the draft cannot fix", () => {
		const view = describeFeedbackSend(rejected(), RECEIVED_AT);
		expect(view.canSend).toBe(false);
		expect(view.sendLabel).toBe("Send");
		expect(view.failureMessage).toBe(
			"Dure couldn't accept this report: feedback rejected: too large",
		);
	});

	it("keeps Retry for a rejection naming a field the draft can change", () => {
		const isFixable = (field: string | undefined) => field === "contact";

		const fixable = describeFeedbackSend(rejected("contact"), 0, isFixable);
		expect(fixable.rejectedField).toBe("contact");
		expect(fixable.canSend).toBe(true);
		expect(fixable.sendLabel).toBe("Retry");

		const other = describeFeedbackSend(rejected("body"), 0, isFixable);
		expect(other.rejectedField).toBe("body");
		expect(other.canSend).toBe(false);
	});

	it("names the service, not the payload, for temporary and network failures", () => {
		const temporary = describeFeedbackSend(
			failedFeedbackSend(
				new FeedbackSubmitError(
					"temporary",
					"feedback temporarily unavailable (503)",
				),
				RECEIVED_AT,
			),
			RECEIVED_AT,
		);
		expect(temporary.canSend).toBe(true);
		expect(temporary.failureMessage).toMatch(/temporarily unavailable/);

		const network = describeFeedbackSend(
			failedFeedbackSend(new Error("offline"), RECEIVED_AT),
			RECEIVED_AT,
		);
		expect(network.canSend).toBe(true);
		expect(network.failureMessage).toMatch(
			/Couldn't reach the feedback service/,
		);
	});
});

describe("feedbackSendStatusAfterEdit", () => {
	it("clears a verdict on the previous payload", () => {
		expect(
			feedbackSendStatusAfterEdit({ kind: "sent", reference: "f-1" }),
		).toEqual({ kind: "idle" });
		expect(feedbackSendStatusAfterEdit(rejected("contact"))).toEqual({
			kind: "idle",
		});
		expect(
			feedbackSendStatusAfterEdit(
				failedFeedbackSend(new Error("offline"), RECEIVED_AT),
			),
		).toEqual({ kind: "idle" });
	});

	it("keeps a send in flight and a running rate limit", () => {
		const sending: FeedbackSendStatus = { kind: "sending" };
		expect(feedbackSendStatusAfterEdit(sending)).toBe(sending);
		const limited = rateLimited(730);
		expect(feedbackSendStatusAfterEdit(limited)).toBe(limited);
	});
});

import { afterEach, expect, it, vi } from "vitest";
import { followDeliveryWait, hasDeliveryWait, hasUnansweredReceipt } from "./deliveryWait";

afterEach(() => vi.useRealTimers());

it("reads only a visible waiting page, without overlapping, and stops after release", async () => {
	vi.useFakeTimers();
	let visible = false;
	let finish: () => void = () => {};
	const read = vi.fn(() => new Promise<void>((resolve) => { finish = resolve; }));
	const stop = followDeliveryWait(read, () => visible);
	await vi.advanceTimersByTimeAsync(6_000);
	expect(read).not.toHaveBeenCalled();
	visible = true;
	await vi.advanceTimersByTimeAsync(6_000);
	expect(read).toHaveBeenCalledTimes(1);
	await vi.advanceTimersByTimeAsync(60_000);
	expect(read).toHaveBeenCalledTimes(1);
	stop();
	finish();
	await vi.advanceTimersByTimeAsync(60_000);
	expect(read).toHaveBeenCalledTimes(1);
});

it("polls only until the agent takes the retraction", () => {
	for (const retractionTaken of [false, true]) {
		const deleted = {
			id: "m", conversation: "c", seq: 1, author: "mina", body: "", mentions: [], clientId: "q", createdAtMs: 1,
			replies: 0, deletedAtMs: 2, agentDelivery: { previouslyTaken: true, retractionTaken },
		};
		expect(hasDeliveryWait([deleted])).toBe(!retractionTaken);
		expect(hasUnansweredReceipt([deleted])).toBe(!retractionTaken);
	}
});

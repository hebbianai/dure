import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { settleWithin } from "@/lib/scheduling/settleWithin";

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

describe("a wait bounded in time", () => {
	it("gives what settles in time, and leaves no timer behind", async () => {
		await expect(
			settleWithin(Promise.resolve("answered"), 1_000, "unknown"),
		).resolves.toBe("answered");
		expect(vi.getTimerCount()).toBe(0);
	});

	it("gives the fallback when nothing settles in time", async () => {
		let answer: string | undefined;
		void settleWithin(new Promise<string>(() => {}), 1_000, "unknown").then(
			(value) => {
				answer = value;
			},
		);
		await vi.advanceTimersByTimeAsync(999);
		expect(answer).toBeUndefined();
		await vi.advanceTimersByTimeAsync(1);
		expect(answer).toBe("unknown");
	});

	it("still rejects with a failure that comes first, and clears its timer", async () => {
		await expect(
			settleWithin(Promise.reject(new Error("refused")), 1_000, "unknown"),
		).rejects.toThrow("refused");
		expect(vi.getTimerCount()).toBe(0);
	});
});

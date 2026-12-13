import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { retries } from "@/lib/team/client/pacing";

describe("retries", () => {
	beforeEach(() => {
		vi.useFakeTimers();
		// No spread: each wait is exactly its own length.
		vi.spyOn(Math, "random").mockReturnValue(0);
	});
	afterEach(() => {
		vi.restoreAllMocks();
		vi.useRealTimers();
	});

	/** How long `wait` lasts. */
	const lasts = async (wait: Promise<void>) => {
		const from = Date.now();
		let until: number | undefined;
		void wait.then(() => {
			until = Date.now();
		});
		while (until === undefined) await vi.advanceTimersByTimeAsync(100);
		return until - from;
	};

	it("waits longer each time up to the longest, and never shorter than the host asked", async () => {
		const tries = retries(1_000);
		expect(await lasts(tries.wait())).toBe(1_000);
		expect(await lasts(tries.wait())).toBe(2_000);
		expect(await lasts(tries.wait(60_000))).toBe(60_000);
		for (let each = 0; each < 5; each += 1) await lasts(tries.wait());
		expect(await lasts(tries.wait())).toBe(30_000);
	});

	it("ends its own wait once the host is found, and starts short again", async () => {
		const tries = retries(1_000);
		for (let each = 0; each < 5; each += 1) await lasts(tries.wait());
		const long = tries.wait();
		tries.wake();
		expect(await lasts(long)).toBeLessThanOrEqual(100);
		expect(await lasts(tries.wait())).toBe(1_000);
	});

	it("lets a wait the host asked for go on, and no longer than it asked", async () => {
		const tries = retries(1_000);
		const asked = tries.wait(5_000);
		tries.wake();
		expect(await lasts(asked)).toBe(5_000);
		// The store's own wait had grown past what the host asks.
		for (let each = 0; each < 5; each += 1) await lasts(tries.wait());
		const long = tries.wait(2_000);
		await vi.advanceTimersByTimeAsync(500);
		tries.wake();
		expect(await lasts(long)).toBe(1_500);
	});
});

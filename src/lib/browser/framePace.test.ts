import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	AFTER_INPUT_MS,
	FramePace,
	STILL_REPEATS,
	STILL_READ_MS,
} from "./framePace";

describe("Browser pane frame pace (#1207)", () => {
	beforeEach(() => vi.useFakeTimers());
	afterEach(() => vi.useRealTimers());

	const settled = async (promise: Promise<void>) => {
		let done = false;
		void promise.then(() => {
			done = true;
		});
		await vi.advanceTimersByTimeAsync(0);
		return done;
	};

	it("reads at full rate while frames differ, and about once a second once they repeat", async () => {
		const pace = new FramePace();
		for (const image of ["a", "b", "c", "d", "e"]) {
			pace.shown(image);
			expect(await settled(pace.next())).toBe(true);
		}
		for (let repeat = 1; repeat < STILL_REPEATS; repeat++) {
			pace.shown("e");
			expect(pace.still).toBe(false);
		}
		pace.shown("e");
		expect(pace.still).toBe(true);
		const next = pace.next();
		expect(await settled(next)).toBe(false);
		await vi.advanceTimersByTimeAsync(STILL_READ_MS - 1);
		expect(await settled(next)).toBe(false);
		await vi.advanceTimersByTimeAsync(1);
		expect(await settled(next)).toBe(true);
		// The first frame that differs is back at full rate.
		pace.shown("f");
		expect(pace.still).toBe(false);
	});

	it("goes back to full rate the moment the person does something, and stays there a while", async () => {
		const pace = new FramePace();
		for (let frame = 0; frame <= STILL_REPEATS; frame++) pace.shown("still");
		const next = pace.next();
		expect(await settled(next)).toBe(false);
		pace.wake();
		expect(await settled(next)).toBe(true);
		// A click's page load shows the old frame for a while: no slowing yet.
		for (let frame = 0; frame <= STILL_REPEATS * 3; frame++) pace.shown("still");
		expect(pace.still).toBe(false);
		await vi.advanceTimersByTimeAsync(AFTER_INPUT_MS);
		expect(pace.still).toBe(true);
	});

	it("a resume ends the pause without speeding up", async () => {
		const pace = new FramePace();
		for (let frame = 0; frame <= STILL_REPEATS; frame++) pace.shown("still");
		const paused = pace.next();
		pace.resume();
		expect(await settled(paused)).toBe(true);
		expect(pace.still).toBe(true);
	});

	it("a newer pause replaces an older one, so a wake never leaves a read behind", async () => {
		const pace = new FramePace();
		for (let frame = 0; frame <= STILL_REPEATS; frame++) pace.shown("still");
		const first = pace.next();
		const second = pace.next();
		expect(await settled(first)).toBe(true);
		expect(await settled(second)).toBe(false);
		pace.wake();
		expect(await settled(second)).toBe(true);
	});
});

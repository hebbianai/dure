import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createRelists } from "@/lib/team/client/groundRelists";

describe("createRelists", () => {
	beforeEach(() => vi.useFakeTimers());
	afterEach(() => vi.useRealTimers());

	it("lists again at once while each read leaves fewer, and stops when none are left", () => {
		const list = vi.fn();
		const relists = createRelists(list, 1_000);
		expect(relists.after("org", 9)).toBe(true);
		expect(relists.after("org", 1)).toBe(true);
		expect(relists.after("org", 0)).toBe(false);
		vi.advanceTimersByTime(5_000);
		expect(list).not.toHaveBeenCalled();
	});

	it("lists again only after the wait when a read leaves no fewer, or was refused", () => {
		const list = vi.fn();
		const relists = createRelists(list, 1_000);
		relists.after("org", 3);
		expect(relists.after("org", 3)).toBe(false);
		vi.advanceTimersByTime(999);
		expect(list).not.toHaveBeenCalled();
		vi.advanceTimersByTime(1);
		expect(list).toHaveBeenCalledTimes(1);
		// Refused, the count stays, and the list is read after the wait again.
		expect(relists.after("org", undefined)).toBe(false);
		vi.advanceTimersByTime(1_000);
		expect(list).toHaveBeenCalledTimes(2);
		// A later read that leaves fewer goes on at once, and the wait goes.
		relists.after("org", undefined);
		expect(relists.after("org", 1)).toBe(true);
		vi.advanceTimersByTime(5_000);
		expect(list).toHaveBeenCalledTimes(2);
	});

	it("asks nothing after a refused read where none were left, nor once stopped", () => {
		const list = vi.fn();
		const relists = createRelists(list, 1_000);
		expect(relists.after("org", undefined)).toBe(false);
		relists.after("other", 2);
		relists.after("other", 2);
		relists.stop();
		vi.advanceTimersByTime(5_000);
		expect(list).not.toHaveBeenCalled();
	});

	it("reads the list for a conversation the person opened only if the watch has not told of it by then", () => {
		const list = vi.fn();
		const relists = createRelists(list, 20_000, 2_000);
		let listed = false;
		relists.opened("org", () => listed);
		vi.advanceTimersByTime(1_999);
		expect(list).not.toHaveBeenCalled();
		vi.advanceTimersByTime(1);
		expect(list).toHaveBeenCalledTimes(1);
		// Told of meanwhile: nothing more is read.
		relists.opened("org", () => listed);
		listed = true;
		vi.advanceTimersByTime(2_000);
		expect(list).toHaveBeenCalledTimes(1);
		// Nor once stopped.
		listed = false;
		relists.opened("org", () => listed);
		relists.stop();
		vi.advanceTimersByTime(2_000);
		expect(list).toHaveBeenCalledTimes(1);
	});
});

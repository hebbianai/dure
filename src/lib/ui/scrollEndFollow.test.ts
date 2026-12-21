import { describe, expect, it } from "vitest";
import { createScrollEndFollow } from "@/lib/ui/scrollEndFollow";

describe("createScrollEndFollow", () => {
	it("follows from the start and stops when the person scrolls away", () => {
		const follow = createScrollEndFollow();
		expect(follow.following).toBe(true);
		follow.scrolled(900, false);
		expect(follow.following).toBe(false);
		follow.scrolled(1000, true);
		expect(follow.following).toBe(true);
	});

	it("decides nothing from a report that repeats the last offset", () => {
		const follow = createScrollEndFollow();
		follow.scrolled(1000, true);
		// Rows arrived below; the same offset is reported again after layout.
		follow.scrolled(1000, false);
		expect(follow.following).toBe(true);
	});

	it("lets the list's own write start following but never stop it", () => {
		const follow = createScrollEndFollow();
		follow.wrote(400, 1000);
		// The write's report arrives after a row was added below its end.
		follow.scrolled(1000, false);
		expect(follow.following).toBe(true);

		follow.scrolled(600, false);
		expect(follow.following).toBe(false);
		follow.wrote(600, 800);
		follow.scrolled(800, false);
		expect(follow.following).toBe(false);
		follow.wrote(800, 1200);
		follow.scrolled(1200, true);
		expect(follow.following).toBe(true);
	});

	it("takes only the next report as a write's echo", () => {
		const follow = createScrollEndFollow();
		follow.wrote(300, 0);
		follow.scrolled(0, false);
		expect(follow.following).toBe(true);
		follow.scrolled(1000, true);
		// The person returns to the offset the list once wrote.
		follow.scrolled(0, false);
		expect(follow.following).toBe(false);
	});

	it("expects no echo from a write that did not move the offset", () => {
		const follow = createScrollEndFollow();
		follow.scrolled(1000, true);
		follow.wrote(0, 0);
		// The person scrolls to the top: the write above was never reported.
		follow.scrolled(0, false);
		expect(follow.following).toBe(false);
	});

	it("lets the person's scroll before a write's report decide", () => {
		const follow = createScrollEndFollow();
		follow.wrote(400, 1000);
		follow.scrolled(700, false);
		expect(follow.following).toBe(false);
	});

	it("follows at once on an explicit jump, before its scroll is reported", () => {
		const follow = createScrollEndFollow();
		follow.scrolled(0, false);
		expect(follow.following).toBe(false);
		follow.follow();
		expect(follow.following).toBe(true);
	});

	it("stops following at a jump away from the end, which the write's report alone would not", () => {
		const follow = createScrollEndFollow();
		follow.wrote(1000, 300);
		follow.scrolled(300, false);
		expect(follow.following).toBe(true);

		follow.unfollow();
		follow.wrote(300, 200);
		follow.scrolled(200, false);
		expect(follow.following).toBe(false);
		// The person scrolls back to the end.
		follow.scrolled(1000, true);
		expect(follow.following).toBe(true);
	});
});

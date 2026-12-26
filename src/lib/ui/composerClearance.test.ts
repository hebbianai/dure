import { describe, expect, it } from "vitest";
import { noticeLift } from "@/lib/ui/composerClearance";

const box = (left: number, top: number, right: number, bottom: number) => ({ left, top, right, bottom });

describe("noticeLift", () => {
	const notice = box(100, 740, 400, 784);
	const composer = (place: ReturnType<typeof box>, controls = place) => ({ place, controls });

	it("leaves a notice where no composer is below it", () => {
		expect(noticeLift(notice, 0, [])).toBe(0);
		expect(noticeLift(notice, 0, [composer(box(400, 700, 900, 800))])).toBe(0);
		expect(noticeLift(notice, 0, [composer(box(0, 300, 500, 400))])).toBe(0);
	});

	it("raises it above the composer it would cover", () => {
		expect(784 - noticeLift(notice, 0, [composer(box(0, 700, 500, 800))])).toBe(692);
	});

	it("raises it above the next composer too when the first sends it there", () => {
		const composers = [composer(box(0, 640, 200, 690)), composer(box(200, 700, 500, 800))];
		expect(784 - noticeLift(notice, 0, composers)).toBe(632);
	});

	it("clears only the controls where the pane has no room above the rest", () => {
		const tall = composer(box(0, 520, 500, 800), box(0, 720, 500, 792));
		expect(784 - noticeLift(notice, 500, [tall])).toBe(712);
	});

	it("never goes past the top of the pane", () => {
		expect(noticeLift(notice, 730, [composer(box(0, 735, 500, 800))])).toBe(10);
	});
});

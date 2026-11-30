import { describe, expect, it } from "vitest";
import { inactiveDesktopSkipsRendering } from "./inactiveDesktopPresentation";

const settled = {
	active: false,
	mountSettled: true,
};

describe("inactiveDesktopSkipsRendering", () => {
	it("skips a settled inactive desktop, frozen or warm alike", () => {
		expect(inactiveDesktopSkipsRendering(settled)).toBe(true);
	});

	it("never skips the active desktop, even while its tier lags", () => {
		// Tier reconciliation runs in an effect one frame after the switch
		// commits; active has to win so the visited desktop never shows blank.
		expect(inactiveDesktopSkipsRendering({ ...settled, active: true })).toBe(
			false,
		);
	});

	it("does not skip right after mount, while Dockview restores its layout", () => {
		expect(
			inactiveDesktopSkipsRendering({ ...settled, mountSettled: false }),
		).toBe(false);
	});
});

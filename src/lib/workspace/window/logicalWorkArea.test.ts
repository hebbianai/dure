import { describe, expect, it } from "vitest";
import { logicalWorkArea } from "@/lib/workspace/window/logicalWorkArea";

describe("logicalWorkArea", () => {
	const workArea = {
		position: { x: -3840, y: 50 },
		size: { width: 3840, height: 2110 },
	};

	it("is the display's work area divided by its scale", () => {
		expect(logicalWorkArea({ scaleFactor: 2, workArea })).toEqual({
			x: -1920,
			y: 25,
			width: 1920,
			height: 1055,
		});
	});

	it("is none for a display whose scale or work area cannot be used", () => {
		expect(logicalWorkArea(null)).toBeNull();
		expect(logicalWorkArea(undefined)).toBeNull();
		for (const scaleFactor of [0, -1, Number.NaN, Number.POSITIVE_INFINITY])
			expect(logicalWorkArea({ scaleFactor, workArea })).toBeNull();
		for (const size of [
			{ width: 0, height: 2110 },
			{ width: 3840, height: 0 },
			{ width: Number.NaN, height: 2110 },
		])
			expect(
				logicalWorkArea({ scaleFactor: 2, workArea: { ...workArea, size } }),
			).toBeNull();
	});
});

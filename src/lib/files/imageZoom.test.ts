import { describe, expect, it } from "vitest";
import {
	MAX_ZOOM,
	MIN_ZOOM,
	clampZoom,
	stepZoom,
	wheelZoom,
} from "@/lib/files/imageZoom";

describe("imageZoom", () => {
	it("클램프 — 범위 밖과 비정상 입력을 정리한다", () => {
		expect(clampZoom(0.01)).toBe(MIN_ZOOM);
		expect(clampZoom(100)).toBe(MAX_ZOOM);
		expect(clampZoom(Number.NaN)).toBe(1);
		expect(clampZoom(Number.POSITIVE_INFINITY)).toBe(1);
	});

	it("스텝 줌은 왕복해도 원래 배율로 돌아온다", () => {
		const zoomedIn = stepZoom(1, 1);
		expect(zoomedIn).toBeCloseTo(1.25);
		expect(stepZoom(zoomedIn, -1)).toBeCloseTo(1);
	});

	it("휠 줌 — 위로(음수 deltaY) 확대, 아래로 축소, 클램프 준수", () => {
		expect(wheelZoom(1, -400)).toBeCloseTo(Math.E);
		expect(wheelZoom(1, 400)).toBeCloseTo(1 / Math.E);
		expect(wheelZoom(MAX_ZOOM, -4000)).toBe(MAX_ZOOM);
	});
});

import { describe, expect, it } from "vitest";
import {
	MAX_ZOOM,
	MIN_ZOOM,
	clampZoom,
	stepZoom,
	wheelZoom,
	zoomScrollAnchor,
	zoomScrollTarget,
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

	it("anchors zoom transitions from fit or non-overflowing views to center", () => {
		expect(
			zoomScrollAnchor(
				{
					scrollLeft: 0,
					scrollTop: 0,
					scrollWidth: 400,
					scrollHeight: 300,
					clientWidth: 400,
					clientHeight: 300,
				},
				false,
			),
		).toEqual({ rx: 0.5, ry: 0.5 });

		expect(
			zoomScrollTarget(
				{ scrollWidth: 2000, scrollHeight: 1200, clientWidth: 400, clientHeight: 300 },
				{ rx: 0.5, ry: 0.5 },
			),
		).toEqual({ scrollLeft: 800, scrollTop: 450 });
	});

	it("preserves the panned viewport center ratio across repeated zoom changes", () => {
		const anchor = zoomScrollAnchor(
			{
				scrollLeft: 1000,
				scrollTop: 300,
				scrollWidth: 2000,
				scrollHeight: 1200,
				clientWidth: 400,
				clientHeight: 300,
			},
			true,
		);
		expect(anchor.rx).toBeCloseTo(0.6);
		expect(anchor.ry).toBeCloseTo(0.375);

		const target = zoomScrollTarget(
			{ scrollWidth: 3000, scrollHeight: 1800, clientWidth: 400, clientHeight: 300 },
			anchor,
		);
		expect(target.scrollLeft).toBeCloseTo(1600);
		expect(target.scrollTop).toBeCloseTo(525);
	});
});

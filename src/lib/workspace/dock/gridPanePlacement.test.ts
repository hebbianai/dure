import type { DockviewApi } from "dockview-react";
import { describe, expect, it } from "vitest";
import {
	autoSplitPosition,
	pickAutoSplit,
	readableSplit,
	rightRailPosition,
} from "@/lib/workspace/dock/gridPanePlacement";

describe("rightRailPosition measurement boundary", () => {
	const panel = (id: string, width: number, component = "agent") => ({
		id,
		api: { component },
		group: { id, api: { width, isVisible: true, location: { type: "grid" } } },
	});

	it("leaves the first pane unpositioned", () => {
		expect(
			rightRailPosition({ width: 1200, panels: [] } as unknown as DockviewApi),
		).toBeUndefined();
	});

	it.each([undefined, 0, -1, Number.NaN, Number.POSITIVE_INFINITY])(
		"does not request an absolute width before the workspace is measured: %s",
		(width) => {
			expect(
				rightRailPosition({
					width,
					panels: [panel("agent:first", 1200)],
				} as unknown as DockviewApi),
			).toEqual({ direction: "right" });
		},
	);

	it("uses terminal widths when no visible agent width is usable", () => {
		expect(
			rightRailPosition({
				width: 1200,
				panels: [
					panel("term:first", 1200, "terminal"),
					panel("agent:unmeasured", 0),
					panel("agent:invalid", Number.NaN),
				],
			} as unknown as DockviewApi),
		).toEqual({ direction: "right", initialWidth: 600 });
	});

	it("leaves default sizing to Dockview when neither agent nor terminal width is usable", () => {
		expect(
			rightRailPosition({
				width: 1200,
				panels: [
					panel("file:first", 1200, "file"),
					panel("term:unmeasured", 0, "terminal"),
					panel("agent:invalid", Number.NaN),
				],
			} as unknown as DockviewApi),
		).toEqual({ direction: "right" });
	});

	it("counts each visible grid terminal group once in the fallback", () => {
		const first = panel("term:first", 400, "terminal");
		const hidden = panel("term:hidden", 1200, "terminal");
		hidden.group.api.isVisible = false;
		const floating = panel("term:floating", 1200, "terminal");
		floating.group.api.location.type = "floating";
		expect(
			rightRailPosition({
				width: 1200,
				panels: [
					first,
					{ ...first, id: "term:tab" },
					panel("term:second", 800, "terminal"),
					hidden,
					floating,
					panel("file:first", 1200, "file"),
				],
			} as unknown as DockviewApi),
		).toEqual({ direction: "right", initialWidth: 400 });
	});

	it.each(["slot", "launcher:previous", "term:previous", "agent:current"])(
		"measures actual Agent content at %s, ignoring historical Agent spellings",
		(panelId) => {
			expect(
				rightRailPosition({
					width: 1200,
					panels: [panel(panelId, 600), panel("agent:old", 1200, "terminal")],
				} as unknown as DockviewApi),
			).toEqual({ direction: "right", initialWidth: 400 });
		},
	);
});

describe("readableSplit", () => {
	const minimumSize = { width: 480, height: 300 };
	it("takes the first direction whose halves both fit, in the caller's order", () => {
		const pane = { width: 1200, height: 900 };
		expect(readableSplit(pane, ["below", "right"], minimumSize)).toEqual({
			direction: "below",
			fits: true,
			score: 1.5,
		});
		expect(readableSplit(pane, ["right", "below"], minimumSize).direction).toBe(
			"right",
		);
	});
	it("still splits a pane too small for either half, the more readable way", () => {
		// A 160 px strip below, or two 400 px wide halves beside each other.
		expect(
			readableSplit(
				{ width: 800, height: 325 },
				["below", "right"],
				minimumSize,
			),
		).toEqual({ direction: "right", fits: false, score: 400 / 480 });
		expect(
			readableSplit(
				{ width: 400, height: 450 },
				["below", "right"],
				minimumSize,
			),
		).toEqual({ direction: "below", fits: false, score: 0.75 });
	});
	it.each([0, Number.NaN])(
		"splits an unmeasured pane (%s) the first way",
		(size) => {
			expect(
				readableSplit(
					{ width: size, height: size },
					["below", "right"],
					minimumSize,
				).direction,
			).toBe("below");
		},
	);
});

describe("agent readability targets", () => {
	const minimumSize = { width: 480, height: 300 };
	it.each([
		{ width: 800, height: 900, direction: "below" },
		{ width: 1200, height: 450, direction: "right" },
		{ width: 900, height: 600, direction: "below" },
	])(
		"tries both axes for a nearby $width x $height pane",
		({ width, height, direction }) => {
			expect(
				pickAutoSplit([{ id: "parent", width, height }], "parent", minimumSize),
			).toEqual({ referenceGroupId: "parent", direction });
		},
	);
	it("chooses another fitting pane before an oversized but unreadable strip", () => {
		expect(
			pickAutoSplit(
				[
					{ id: "parent", width: 800, height: 450 },
					{ id: "wide-strip", width: 4000, height: 200 },
					{ id: "narrow-strip", width: 300, height: 3000 },
					{ id: "fits", width: 800, height: 900 },
				],
				"parent",
				minimumSize,
			),
		).toEqual({ referenceGroupId: "fits", direction: "below" });
	});
	it("keeps a full Space usable with the best available split instead of repeatedly splitting the caller", () => {
		expect(
			pickAutoSplit(
				[
					{ id: "parent", width: 400, height: 450 },
					{ id: "larger", width: 800, height: 450 },
				],
				"parent",
				minimumSize,
			),
		).toEqual({ referenceGroupId: "larger", direction: "right" });
	});
	it.each([0, -1, Number.NaN, Number.POSITIVE_INFINITY])(
		"ignores invalid measurements: %s",
		(width) => {
			const candidates = [{ id: "invalid", width, height: 900 }];
			expect(pickAutoSplit(candidates, "invalid", minimumSize)).toBeUndefined();
		},
	);
	it("excludes hidden, floating and popout groups even when they are the preferred pane", () => {
		const group = (id: string, type = "grid", isVisible = true) => ({
			id,
			api: { width: 1600, height: 900, location: { type }, isVisible },
		});
		const hidden = group("hidden", "grid", false);
		const visible = group("visible");
		const api = {
			panels: [{ id: "parent", group: hidden }],
			activeGroup: hidden,
			groups: [
				hidden,
				group("floating", "floating"),
				group("popout", "popout"),
				visible,
			],
			getPanel: () => ({ group: hidden }),
		} as unknown as DockviewApi;
		expect(
			autoSplitPosition(api, { preferredPanelId: "parent", minimumSize }),
		).toEqual({ referenceGroup: "visible", direction: "right" });
	});
});

describe("pickAutoSplit", () => {
	const grid = [
		{ id: "small", width: 800, height: 450 },
		{ id: "big", width: 800, height: 900 },
	];

	it("활성 그룹을 그 그룹의 긴 축으로 쪼갠다 — 가장 큰 그룹이 아니라", () => {
		expect(pickAutoSplit(grid, "small")).toEqual({
			referenceGroupId: "small",
			direction: "right",
		});
		expect(pickAutoSplit(grid, "big")).toEqual({
			referenceGroupId: "big",
			direction: "below",
		});
	});

	it("긴 축 반쪽이 하한 미달이면 다른 축을 시도한다", () => {
		// 630×500: right는 315(<320) 탈락, below는 250(≥220) 통과.
		expect(pickAutoSplit([{ id: "a", width: 630, height: 500 }], "a")).toEqual({
			referenceGroupId: "a",
			direction: "below",
		});
	});

	it("정사각형은 가로 분할 — 내용이 가로로 긴 매체다", () => {
		expect(
			pickAutoSplit([{ id: "a", width: 900, height: 900 }], "a")?.direction,
		).toBe("right");
	});

	it("두 축 모두 하한 미달이면 가장 큰 그룹 규칙으로 폴백한다", () => {
		expect(
			pickAutoSplit([{ id: "tiny", width: 600, height: 400 }, ...grid], "tiny"),
		).toEqual({ referenceGroupId: "big", direction: "below" });
	});

	it("활성 그룹을 모르면(floating 활성 등) 가장 큰 그룹 규칙", () => {
		expect(pickAutoSplit(grid, undefined)).toEqual({
			referenceGroupId: "big",
			direction: "below",
		});
	});

	it("연속 추가 시뮬레이션: 활성(직전 추가) 기준 스파이럴이 격자로 수렴", () => {
		// 1600×900 하나에서 시작, 새 pane이 활성이 된다고 가정.
		const first = pickAutoSplit([{ id: "g1", width: 1600, height: 900 }], "g1");
		expect(first?.direction).toBe("right"); // 좌|우
		const second = pickAutoSplit(
			[
				{ id: "g1", width: 800, height: 900 },
				{ id: "g2", width: 800, height: 900 },
			],
			"g2",
		);
		expect(second).toEqual({ referenceGroupId: "g2", direction: "below" }); // 우측 기둥 위/아래
		const third = pickAutoSplit(
			[
				{ id: "g1", width: 800, height: 900 },
				{ id: "g2", width: 800, height: 450 },
				{ id: "g3", width: 800, height: 450 },
			],
			"g3",
		);
		expect(third).toEqual({ referenceGroupId: "g3", direction: "right" }); // 우하단 좌|우
	});
});

// Prefer a nearby split that fits, then another readable group. Existing panes
// keep their topology; placement only divides the chosen group's available space.
import type { DockviewApi } from "dockview-react";
import { restoreMaximizedPane } from "@/lib/workspace/pane/paneMaximize";
import type { PanelPosition } from "@/lib/workspace/pane/panePlacement";

export interface PlacementCandidate {
	id: string;
	width: number;
	height: number;
}

export interface GridSplitChoice {
	referenceGroupId: string;
	direction: "right" | "below";
}

/** Ordinary terminals or explicit rail placements form a full-height right rail.
 * Match visible Agent groups, falling back to terminals before the first Agent.
 * Use their post-add mean width, counting a tabbed group once.
 *
 * Placement precedes an open, and opening restores a maximized pane first, so
 * placement measures the real layout rather than the one maximized pane. */
export function rightRailPosition(api: DockviewApi): PanelPosition | undefined {
	if (api.panels.length === 0) return undefined;
	restoreMaximizedPane(api);
	if (!Number.isFinite(api.width) || api.width <= 0)
		return { direction: "right" };
	const agentWidths = new Map<string, number>();
	const terminalWidths = new Map<string, number>();
	for (const panel of api.panels) {
		const { group } = panel;
		const width = group.api.width;
		if (
			group.api.location.type === "grid" &&
			group.api.isVisible &&
			Number.isFinite(width) &&
			width > 0
		) {
			if (panel.api.component === "agent") agentWidths.set(group.id, width);
			else if (panel.api.component === "terminal")
				terminalWidths.set(group.id, width);
		}
	}
	const widths = agentWidths.size > 0 ? agentWidths : terminalWidths;
	if (widths.size === 0) return { direction: "right" };
	const meanWidth =
		[...widths.values()].reduce((sum, width) => sum + width, 0) / widths.size;
	// Existing widths scale by (W - x) / W, so a peer rail needs x = mean / (1 + mean / W).
	// Reusing the pre-add mean would request all available width for a second pane.
	return {
		direction: "right",
		initialWidth: Math.round(meanWidth / (1 + meanWidth / api.width)),
	};
}

export interface PaneSize {
	readonly width: number;
	readonly height: number;
}

type SplitDirection = GridSplitChoice["direction"];

interface ReadableSplit {
	readonly direction: SplitDirection;
	/** Both halves meet the minimum size. */
	readonly fits: boolean;
	/** The smaller half's share of the minimum size; 1 or more fits. */
	readonly score: number;
}

const DEFAULT_MINIMUM: PaneSize = { width: 320, height: 220 };
const measured = ({ width, height }: PaneSize) =>
	Number.isFinite(width) && width > 0 && Number.isFinite(height) && height > 0;
const longAxisFirst = ({
	width,
	height,
}: PaneSize): readonly [SplitDirection, SplitDirection] =>
	width >= height ? ["right", "below"] : ["below", "right"];

/** How to split `pane` into two readable halves: the first of `directions`
 * whose halves both meet `minimumSize`, otherwise the one whose halves come
 * closest to it. Minimum sizes are readability targets, not hard
 * constraints, so a pane always has a split; one not measured yet takes the
 * first direction. */
export function readableSplit(
	pane: PaneSize,
	directions: readonly [SplitDirection, ...SplitDirection[]],
	minimumSize: PaneSize,
): ReadableSplit {
	const splits = directions.map((direction): ReadableSplit => {
		const score = Math.min(
			pane.width / (direction === "right" ? 2 : 1) / minimumSize.width,
			pane.height / (direction === "below" ? 2 : 1) / minimumSize.height,
		);
		return { direction, fits: score >= 1, score };
	});
	return (
		splits.find((split) => split.fits) ??
		splits.reduce((best, split) => (split.score > best.score ? split : best))
	);
}

/** Minimum sizes are readability targets, not hard constraints: a full Space
 * still accepts visible panes, using the split closest to meeting both targets. */
export function pickAutoSplit(
	candidates: readonly PlacementCandidate[],
	activeGroupId: string | undefined,
	minimumSize: PaneSize = DEFAULT_MINIMUM,
): GridSplitChoice | undefined {
	const splits = candidates
		.filter(measured)
		.sort((a, b) => b.width * b.height - a.width * a.height)
		.map((pane) => ({
			referenceGroupId: pane.id,
			...readableSplit(pane, longAxisFirst(pane), minimumSize),
		}));
	const chosen =
		splits.find(
			(split) => split.fits && split.referenceGroupId === activeGroupId,
		) ??
		splits.find((split) => split.fits) ??
		splits.reduce<(typeof splits)[number] | undefined>(
			(best, split) => (!best || split.score > best.score ? split : best),
			undefined,
		);
	return (
		chosen && {
			referenceGroupId: chosen.referenceGroupId,
			direction: chosen.direction,
		}
	);
}

/** 새 패널을 스택하지 않고 별도 그룹으로 분할하는 기본 위치. 첫 패널이면
 *  undefined(전체를 채움), 크기를 아직 모르면(테스트 더블·마운트 직후) 종전
 *  폴백(활성 그룹 오른쪽). floating/popout 그룹은 제외한다. "한 에이전트당 한
 *  패널" — 여러 패널이 한 그룹에 쌓여 탭바 숨김에 가려지는 문제를 막는 계약은
 *  그대로다. */
export function autoSplitPosition(
	api: DockviewApi,
	options: { preferredPanelId?: string; minimumSize?: PaneSize } = {},
): PanelPosition | undefined {
	if (api.panels.length === 0) return undefined;
	// Measure the real layout, as rightRailPosition does.
	restoreMaximizedPane(api);
	const activeGroup =
		(options.preferredPanelId
			? api.getPanel(options.preferredPanelId)?.group
			: undefined) ?? api.activeGroup;
	const grid = pickAutoSplit(
		(api.groups ?? [])
			.filter(
				(group) =>
					group.api?.location?.type === "grid" && group.api.isVisible !== false,
			)
			.map((group) => ({
				id: group.id,
				width: group.api.width,
				height: group.api.height,
			})),
		activeGroup?.api?.location?.type === "grid" ? activeGroup.id : undefined,
		options.minimumSize,
	);
	if (!grid) return { direction: "right" };
	return { referenceGroup: grid.referenceGroupId, direction: grid.direction };
}

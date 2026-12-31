import { type ReactNode, useLayoutEffect, useRef, useState } from "react";
import { t } from "@/lib/i18n";

export interface DetailTableRowSpec {
	readonly key: string;
	readonly label: ReactNode;
	readonly currentCells: ReactNode;
	readonly previousCells?: ReactNode;
	readonly dataRow?: string;
}

interface ScrollLayoutState {
	readonly maxWidth: number | null;
	readonly fadeLeft: boolean;
	readonly fadeRight: boolean;
}

const SCROLL_FADE_PX = 14;
const SCROLL_BOUNDARY_PAD_PX = 4;

interface ScrollBounds {
	readonly viewportWidth: number;
	readonly totalWidth: number;
}

function scrollMaskImage(
	fadeLeft: boolean,
	fadeRight: boolean,
): string | undefined {
	if (fadeLeft && fadeRight) {
		return `linear-gradient(to right, transparent 0px, black ${SCROLL_FADE_PX}px, black calc(100% - ${SCROLL_FADE_PX}px), transparent 100%)`;
	}
	if (fadeRight) {
		return `linear-gradient(to right, black calc(100% - ${SCROLL_FADE_PX}px), transparent 100%)`;
	}
	if (fadeLeft) {
		return `linear-gradient(to right, transparent 0px, black ${SCROLL_FADE_PX}px)`;
	}
	return undefined;
}

function WideDetailRows({
	row,
	hasCompare,
}: {
	row: DetailTableRowSpec;
	hasCompare: boolean;
}) {
	return (
		<>
			<tr data-usage-row={row.dataRow}>
				<td className="py-1 pr-3 text-foreground">{row.label}</td>
				{row.currentCells}
			</tr>
			{hasCompare && (
				<tr
					className="text-muted-foreground"
					data-usage-row={row.dataRow ? `${row.dataRow}:previous` : undefined}
				>
					<td className="py-1 pr-3 pl-5">
						{t("settings.stats.byAgent.previousRow")}
					</td>
					{row.previousCells}
				</tr>
			)}
		</>
	);
}

function StackedDetailRows({
	row,
	hasCompare,
	colSpan,
}: {
	row: DetailTableRowSpec;
	hasCompare: boolean;
	colSpan: number;
}) {
	return (
		<>
			<tr>
				<td colSpan={colSpan} className="pt-2 pb-0.5 text-foreground">
					{row.label}
				</td>
			</tr>
			<tr className="border-t-0" data-usage-row={row.dataRow}>
				{hasCompare && <td className="py-1 pr-2" />}
				{row.currentCells}
			</tr>
			{hasCompare && (
				<tr
					className="text-muted-foreground"
					data-usage-row={row.dataRow ? `${row.dataRow}:previous` : undefined}
				>
					<td className="py-1 pr-2 text-muted-foreground">
						{t("settings.stats.byAgent.previousRow")}
					</td>
					{row.previousCells}
				</tr>
			)}
		</>
	);
}

/**
 * Shared table shell for expanded agent detail tables. Below the width where a
 * table fits, each row's name moves onto its own line above its numbers so the
 * numbers get the full width. If it still overflows, the resting edge snaps to
 * a column boundary with a fade so values are never cut mid-number.
 */
export function UsageDetailTable({
	heading,
	labelHeader,
	metricHeaders,
	metricColCount,
	rows,
	hasCompare,
	note,
	dataAttr,
}: {
	heading?: string;
	labelHeader: string;
	metricHeaders: ReactNode;
	metricColCount: number;
	rows: readonly DetailTableRowSpec[];
	hasCompare: boolean;
	note?: string;
	dataAttr?: string;
}) {
	const containerRef = useRef<HTMLDivElement>(null);
	const scrollerRef = useRef<HTMLDivElement>(null);
	const tableRef = useRef<HTMLTableElement>(null);
	const wideWidthRef = useRef<number | null>(null);
	const scrollBoundsRef = useRef<ScrollBounds | null>(null);
	const prevLayoutKeyRef = useRef<string | null>(null);
	const [stacked, setStacked] = useState(false);
	const [scrollLayout, setScrollLayout] = useState<ScrollLayoutState>({
		maxWidth: null,
		fadeLeft: false,
		fadeRight: false,
	});

	const layoutKey = `${labelHeader}\u0000${hasCompare ? 1 : 0}\u0000${metricColCount}\u0000${rows.map((row) => row.key).join("\u0001")}`;

	useLayoutEffect(() => {
		if (prevLayoutKeyRef.current !== null && prevLayoutKeyRef.current !== layoutKey) {
			wideWidthRef.current = null;
			scrollBoundsRef.current = null;
			setStacked(false);
		}
		prevLayoutKeyRef.current = layoutKey;
	}, [layoutKey]);

	useLayoutEffect(() => {
		const container = containerRef.current;
		const scroller = scrollerRef.current;
		const table = tableRef.current;
		if (!container || !scroller || !table) return;

		const clearScroll = () => {
			scrollBoundsRef.current = null;
			setScrollLayout((prev) =>
				prev.maxWidth === null && !prev.fadeLeft && !prev.fadeRight
					? prev
					: { maxWidth: null, fadeLeft: false, fadeRight: false },
			);
		};

		const updateScrollFades = () => {
			const bounds = scrollBoundsRef.current;
			if (!bounds) return;
			const fadeLeft = scroller.scrollLeft > 1;
			const fadeRight =
				scroller.scrollLeft + bounds.viewportWidth < bounds.totalWidth - 1;
			setScrollLayout((prev) =>
				prev.fadeLeft === fadeLeft && prev.fadeRight === fadeRight
					? prev
					: { ...prev, fadeLeft, fadeRight },
			);
		};

		const measureLayout = () => {
			const available = container.clientWidth;
			if (available <= 0) return;

			if (!stacked) {
				const natural = table.scrollWidth;
				wideWidthRef.current = natural;
				if (natural > available + 1) {
					setStacked(true);
					return;
				}
				clearScroll();
				return;
			}

			if (
				wideWidthRef.current === null ||
				available >= wideWidthRef.current + 1
			) {
				setStacked(false);
				return;
			}

			const totalWidth = table.scrollWidth;
			if (totalWidth <= available + 1) {
				clearScroll();
				return;
			}

			const ths = Array.from(
				table.querySelectorAll<HTMLTableCellElement>("thead th"),
			);
			let boundaryRight = 0;
			for (const th of ths) {
				const right = th.offsetLeft + th.offsetWidth;
				if (right <= available - SCROLL_BOUNDARY_PAD_PX) {
					boundaryRight = right;
				} else {
					break;
				}
			}
			const maxWidth =
				boundaryRight > 0
					? Math.min(available, boundaryRight + SCROLL_BOUNDARY_PAD_PX)
					: null;
			const viewportWidth = maxWidth ?? available;
			scrollBoundsRef.current = { viewportWidth, totalWidth };
			const fadeLeft = scroller.scrollLeft > 1;
			const fadeRight = scroller.scrollLeft + viewportWidth < totalWidth - 1;
			setScrollLayout((prev) =>
				prev.maxWidth === maxWidth &&
				prev.fadeLeft === fadeLeft &&
				prev.fadeRight === fadeRight
					? prev
					: { maxWidth, fadeLeft, fadeRight },
			);
		};

		measureLayout();
		const observer =
			typeof ResizeObserver !== "undefined"
				? new ResizeObserver(measureLayout)
				: null;
		observer?.observe(container);
		scroller.addEventListener("scroll", updateScrollFades, { passive: true });
		return () => {
			observer?.disconnect();
			scroller.removeEventListener("scroll", updateScrollFades);
		};
	}, [stacked, layoutKey]);

	const maskImage = scrollMaskImage(
		scrollLayout.fadeLeft,
		scrollLayout.fadeRight,
	);
	const stackedColCount = metricColCount + (hasCompare ? 1 : 0);

	return (
		<div
			ref={containerRef}
			className="flex flex-col gap-1"
			data-usage-table={dataAttr}
			data-stacked={stacked ? "true" : undefined}
		>
			{heading && (
				<span className="text-[11px] font-medium text-muted-foreground">
					{heading}
				</span>
			)}
			<div
				ref={scrollerRef}
				className="overflow-x-auto"
				style={
					scrollLayout.maxWidth !== null || maskImage
						? {
								maxWidth:
									scrollLayout.maxWidth !== null
										? `${scrollLayout.maxWidth}px`
										: undefined,
								maskImage,
								WebkitMaskImage: maskImage,
							}
						: undefined
				}
			>
				<table
					ref={tableRef}
					className={`w-full border-collapse text-left text-[11px] tabular-nums [&_td]:whitespace-nowrap ${
						stacked
							? "[&_th]:whitespace-normal [&_th]:break-keep [&_th]:leading-tight"
							: "[&_th]:whitespace-nowrap"
					}`}
				>
					<thead>
						<tr className="border-b border-border/60 text-muted-foreground">
							{!stacked ? (
								<th className="py-1 pr-3 font-medium">{labelHeader}</th>
							) : hasCompare ? (
								<th
									className="py-1 pr-2 font-medium"
									aria-label={labelHeader}
								/>
							) : null}
							{metricHeaders}
						</tr>
					</thead>
					<tbody className="divide-y divide-border/40">
						{rows.map((row) =>
							stacked ? (
								<StackedDetailRows
									key={row.key}
									row={row}
									hasCompare={hasCompare}
									colSpan={stackedColCount}
								/>
							) : (
								<WideDetailRows
									key={row.key}
									row={row}
									hasCompare={hasCompare}
								/>
							),
						)}
					</tbody>
				</table>
			</div>
			{note && (
				<p className="text-[11px] leading-relaxed text-muted-foreground">
					{note}
				</p>
			)}
		</div>
	);
}

// A row of the new Work screen's list (#2651) dragged into the main area to
// open beside the conversations open there.
import { readDragTypes } from "@/lib/platform/productDragPayload";
import type { WorkColumnSpan } from "@/lib/work/workColumnScroll";

/** What the drag carries: the type alone says so while it hovers, and the
 * row's key is its data. */
const WORK_CONVERSATION_DRAG_TYPE = "application/x-dure-work-conversation";

type DragTypeEvent = Pick<DragEvent, "type" | "dataTransfer">;

/** Starts the drag of the row `key`. */
export function carryWorkConversation(
	dataTransfer: Pick<DataTransfer, "setData" | "effectAllowed">,
	key: string,
): void {
	dataTransfer.setData(WORK_CONVERSATION_DRAG_TYPE, key);
	dataTransfer.effectAllowed = "move";
}

/** Whether what hovers is a row of the list. */
export function isWorkConversationDrag(event: DragTypeEvent): boolean {
	return readDragTypes(event).includes(WORK_CONVERSATION_DRAG_TYPE);
}

/** Whether a dragleave left the area itself: the pointer stands outside its
 * box. Each thing in the area that the drag crosses is left too, with the
 * pointer still inside. */
export function dragLeftArea(event: {
	clientX: number;
	clientY: number;
	currentTarget: Pick<Element, "getBoundingClientRect">;
}): boolean {
	const box = event.currentTarget.getBoundingClientRect();
	return !(event.clientX >= box.left && event.clientX < box.right && event.clientY >= box.top && event.clientY < box.bottom);
}

/** Whether a `dragleave` truly left `currentTarget`: trusts `relatedTarget`
 * when the browser supplies a destination node (clearing immediately when
 * moving onto an external element), and falls back to bounding-box hit-testing
 * when WebKit leaves `relatedTarget` null. */
export function dragLeftElement(event: {
	readonly clientX: number;
	readonly clientY: number;
	readonly relatedTarget: EventTarget | null;
	readonly currentTarget: Element;
}): boolean {
	if (event.relatedTarget instanceof Node) {
		return !event.currentTarget.contains(event.relatedTarget);
	}
	return dragLeftArea(event);
}

/** The row a drop brings; undefined for anything else. */
export function droppedWorkConversation(
	dataTransfer: Pick<DataTransfer, "getData"> | null | undefined,
): string | undefined {
	return dataTransfer?.getData(WORK_CONVERSATION_DRAG_TYPE) || undefined;
}

/** Where a drop at `x` opens among the open ones, left to right: before the
 * first whose middle is right of it, at the right end past them all. The
 * place marked there makes room for itself, and the place stays the same:
 * what stood left of `x` moves further left, and the rest further right. */
export function workDropPlace(x: number, columns: readonly WorkColumnSpan[]): number {
	const at = columns.findIndex((column) => x < column.start + column.size / 2);
	return at === -1 ? columns.length : at;
}

export interface PinnedRowSpan {
	readonly key: string;
	readonly top: number;
	readonly height: number;
}

export interface PinnedDropTarget {
	/** Rendered row key that anchors both the drop line and the reorder call. */
	readonly anchorKey: string;
	readonly position: "before" | "after";
	/** Visual insertion slot `0..rows.length` among the rendered rows. */
	readonly slot: number;
}

/** Where a dragged Work row lands in the rendered Pinned group: before the
 * first row whose midpoint is below `clientY`, or after the last row. Returns
 * `null` when the dragged row cannot be pinned or dropping at that slot would
 * leave the visible order unchanged. */
export function pinnedDropTarget(
	clientY: number,
	rows: readonly PinnedRowSpan[],
	draggedKey: string,
	canPin: boolean,
): PinnedDropTarget | null {
	if (!canPin || rows.length === 0 || !Number.isFinite(clientY)) return null;
	const found = rows.findIndex((row) => clientY < row.top + row.height / 2);
	const slot = found === -1 ? rows.length : found;
	const sourceIndex = rows.findIndex((row) => row.key === draggedKey);
	if (sourceIndex !== -1) {
		if (slot === sourceIndex || slot === sourceIndex + 1) return null;
		return slot < sourceIndex
			? { anchorKey: rows[slot].key, position: "before", slot }
			: { anchorKey: rows[slot - 1].key, position: "after", slot };
	}
	return slot < rows.length
		? { anchorKey: rows[slot].key, position: "before", slot }
		: { anchorKey: rows[rows.length - 1].key, position: "after", slot };
}

export const DRAG_SCROLL_EDGE_PX = 40;
const DRAG_SCROLL_MIN_PX_PER_SEC = 90;
const DRAG_SCROLL_MAX_PX_PER_SEC = 420;

/** Vertical auto-scroll speed (px/s) while dragging at `clientY` near the top
 * or bottom edge of a scrollable list viewport; 0 in the middle or once the
 * viewport has reached that scroll edge. */
export function dragEdgeScrollSpeed(input: {
	readonly clientY: number;
	readonly top: number;
	readonly bottom: number;
	readonly scrollTop: number;
	readonly scrollHeight: number;
	readonly clientHeight: number;
	readonly edgePx?: number;
}): number {
	const {
		clientY,
		top,
		bottom,
		scrollTop,
		scrollHeight,
		clientHeight,
		edgePx = DRAG_SCROLL_EDGE_PX,
	} = input;
	if (!Number.isFinite(clientY) || scrollHeight <= clientHeight + 1) return 0;
	const viewportHeight = bottom - top;
	if (viewportHeight <= 0) return 0;
	const zone = Math.min(edgePx, viewportHeight / 3);
	if (zone <= 0) return 0;
	if (clientY < top + zone && scrollTop > 0) {
		const ratio = Math.min(1, Math.max(0, (top + zone - clientY) / zone));
		return -(
			DRAG_SCROLL_MIN_PX_PER_SEC +
			(DRAG_SCROLL_MAX_PX_PER_SEC - DRAG_SCROLL_MIN_PX_PER_SEC) * ratio
		);
	}
	if (clientY > bottom - zone && scrollTop + clientHeight < scrollHeight - 1) {
		const ratio = Math.min(1, Math.max(0, (clientY - (bottom - zone)) / zone));
		return (
			DRAG_SCROLL_MIN_PX_PER_SEC +
			(DRAG_SCROLL_MAX_PX_PER_SEC - DRAG_SCROLL_MIN_PX_PER_SEC) * ratio
		);
	}
	return 0;
}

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

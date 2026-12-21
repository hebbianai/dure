import { type DragEvent, type RefObject, useEffect, useState } from "react";
import type { WorkConversationRow } from "@/lib/work/conversationList";
import { opensElsewhere } from "@/lib/work/openConversations";
import { openWorkRowBeside } from "@/lib/work/openWorkRowBeside";
import {
	droppedWorkConversation,
	isWorkConversationDrag,
	workDragScroll,
	workDropPlace,
} from "@/lib/work/workConversationDrag";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

/** A row of the list dragged over the conversations that stand in `scroller`
 * (`shown`: their keys, left to right): the place it would open in, to be
 * marked there, and what the area takes the drag and its drop with. No
 * place while nothing hovers, and none where the drop would change nothing:
 * an open conversation beside itself. A row this window doesn't list
 * (`rowOf` finds none) opens nothing. */
export function useOpenBesideDrop(
	scroller: RefObject<HTMLElement | null>,
	shown: readonly string[],
	rowOf: (key: string) => WorkConversationRow | undefined,
) {
	const [place, setPlace] = useState<number | null>(null);
	const dragged = useWorkConversationStore((state) => state.dragged);
	// A drag that ended, wherever it did, leaves no mark.
	useEffect(() => {
		if (dragged === null) setPlace(null);
	}, [dragged]);
	// Among the conversations alone: the mark between them isn't one.
	const placeAt = (x: number) =>
		workDropPlace(
			x,
			[...(scroller.current?.children ?? [])]
				.filter((each) => each instanceof HTMLElement && each.dataset.slot === "work-column")
				.map((each) => {
					const box = each.getBoundingClientRect();
					return { start: box.left, size: box.width };
				})
				.sort((a, b) => a.start - b.start),
		);
	const opens = (key: string, at: number) => opensElsewhere({ columns: shown, selected: null }, key, at);
	return {
		place,
		onDragOver(event: DragEvent<HTMLElement>) {
			if (!isWorkConversationDrag(event.nativeEvent)) return;
			// Held near an edge, the conversations out of view there come under it.
			const view = event.currentTarget.getBoundingClientRect();
			event.currentTarget.scrollLeft += workDragScroll(event.clientX, { start: view.left, size: view.width });
			const at = placeAt(event.clientX);
			// A row of another window's list is known by its drop alone.
			const key = useWorkConversationStore.getState().dragged;
			const next = key === null || opens(key, at) ? at : null;
			setPlace(next);
			if (next === null) return;
			event.preventDefault();
			event.dataTransfer.dropEffect = "move";
		},
		onDragLeave(event: DragEvent<HTMLElement>) {
			// Each conversation the drag crosses is left too; the area is left
			// where the pointer stands outside it.
			const box = event.currentTarget.getBoundingClientRect();
			const inside =
				event.clientX >= box.left &&
				event.clientX < box.right &&
				event.clientY >= box.top &&
				event.clientY < box.bottom;
			if (!inside) setPlace(null);
		},
		onDrop(event: DragEvent<HTMLElement>) {
			const key = droppedWorkConversation(event.dataTransfer);
			setPlace(null);
			if (key === undefined) return;
			event.preventDefault();
			const at = placeAt(event.clientX);
			const row = rowOf(key);
			if (!row || !opens(key, at)) return;
			// Before the conversation that stands there, wherever the window
			// keeps it among the open ones.
			const before = shown[at];
			const beforeAt = before === undefined ? -1 : useWorkConversationStore.getState().columns.indexOf(before);
			openWorkRowBeside(row, beforeAt === -1 ? undefined : beforeAt);
		},
	};
}

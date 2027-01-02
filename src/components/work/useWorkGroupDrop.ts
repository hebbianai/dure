import { type DragEvent, useEffect, useState } from "react";
import { dragLeftArea, droppedWorkConversation, isWorkConversationDrag } from "@/lib/work/workConversationDrag";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

/** A row of this window's list dragged over one of its groups (#2651):
 * whether the group takes it, to mark its heading meanwhile, and what the
 * group takes the drag and its drop with. `dropOf` gives what dropping the
 * row `key` here does; nothing where it would change nothing. */
export function useWorkGroupDrop(dropOf: (key: string) => (() => void) | undefined) {
	const [over, setOver] = useState(false);
	const dragged = useWorkConversationStore((state) => state.dragged);
	// A drag that ended, wherever it did, leaves no mark.
	useEffect(() => {
		if (dragged === null) setOver(false);
	}, [dragged]);
	const handleDragOver = (event: DragEvent<HTMLElement>) => {
		if (!isWorkConversationDrag(event.nativeEvent)) return;
		const key = useWorkConversationStore.getState().dragged;
		const takes = key !== null && dropOf(key) !== undefined;
		setOver(takes);
		if (!takes) return;
		event.preventDefault();
		event.dataTransfer.dropEffect = "move";
	};
	return {
		over,
		// WebKit routes dragover reliably only when dragenter is also cancelled.
		onDragEnter: handleDragOver,
		onDragOver: handleDragOver,
		onDragLeave(event: DragEvent<HTMLElement>) {
			if (
				event.relatedTarget instanceof Node &&
				event.currentTarget.contains(event.relatedTarget)
			) {
				return;
			}
			if (dragLeftArea(event)) setOver(false);
		},
		onDrop(event: DragEvent<HTMLElement>) {
			setOver(false);
			const key = droppedWorkConversation(event.dataTransfer);
			const drop = key === undefined ? undefined : dropOf(key);
			if (!drop) return;
			event.preventDefault();
			drop();
		},
	};
}

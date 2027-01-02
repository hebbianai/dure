import {
	type DragEvent,
	type RefObject,
	useCallback,
	useEffect,
	useRef,
	useState,
} from "react";
import type { WorkRow } from "@/components/work/useWorkConversations";
import type { AgentPinPosition } from "@/lib/agents/agentPin";
import {
	dragLeftElement,
	droppedWorkConversation,
	isWorkConversationDrag,
	type PinnedDropTarget,
	pinnedDropTarget,
} from "@/lib/work/workConversationDrag";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

export interface WorkPinnedReorder {
	rowByKey(key: string): WorkRow | undefined;
	onPlace(source: WorkRow, target: WorkRow, position: AgentPinPosition): void;
	registerScrollRefresh?(refresh: ((clientY: number) => void) | null): void;
}

function sameDropTarget(
	left: PinnedDropTarget | null,
	right: PinnedDropTarget | null,
): boolean {
	if (left === right) return true;
	if (!left || !right) return false;
	return (
		left.anchorKey === right.anchorKey &&
		left.position === right.position &&
		left.slot === right.slot
	);
}

/** Row-level drop target for the unfolded Pinned group (#5685): supports
 * reordering pinned rows and dragging unpinned app agents directly into a
 * chosen slot, with WebKit-safe dragenter/dragover/dragleave handling and
 * release-time coordinate resolution. */
export function useWorkPinnedDrop({
	enabled,
	sectionRef,
	listRef,
	shown,
	reorder,
	onExpandTruncated,
}: {
	readonly enabled: boolean;
	readonly sectionRef: RefObject<HTMLElement | null>;
	readonly listRef: RefObject<HTMLUListElement | null>;
	readonly shown: readonly WorkRow[];
	readonly reorder: WorkPinnedReorder | undefined;
	readonly onExpandTruncated?: () => void;
}) {
	const [target, setTarget] = useState<PinnedDropTarget | null>(null);
	const dragged = useWorkConversationStore((state) => state.dragged);
	const hoveringRef = useRef(false);

	const clear = useCallback(() => {
		hoveringRef.current = false;
		setTarget((current) => (current === null ? current : null));
	}, []);

	useEffect(() => {
		if (!enabled || dragged === null) clear();
	}, [enabled, dragged, clear]);

	const resolveAt = useCallback(
		(clientY: number, key: string | null): PinnedDropTarget | null => {
			if (!enabled || !reorder || key === null) return null;
			const source = reorder.rowByKey(key);
			if (!source?.agent) return null;
			const items = [...(listRef.current?.children ?? [])]
				.filter(
					(element): element is HTMLElement =>
						element instanceof HTMLElement &&
						element.dataset.workRowKey !== undefined,
				)
				.map((element) => {
					const box = element.getBoundingClientRect();
					return {
						key: element.dataset.workRowKey as string,
						top: box.top,
						height: box.height,
					};
				});
			return pinnedDropTarget(clientY, items, key, true);
		},
		[enabled, listRef, reorder],
	);

	useEffect(() => {
		if (!reorder?.registerScrollRefresh) return;
		if (!enabled) {
			reorder.registerScrollRefresh(null);
			return;
		}
		reorder.registerScrollRefresh((clientY) => {
			if (!hoveringRef.current) return;
			const box = sectionRef.current?.getBoundingClientRect();
			if (box && (clientY < box.top || clientY >= box.bottom)) {
				clear();
				return;
			}
			const key = useWorkConversationStore.getState().dragged;
			const next = resolveAt(clientY, key);
			setTarget((current) => (sameDropTarget(current, next) ? current : next));
		});
		return () => reorder.registerScrollRefresh?.(null);
	}, [enabled, reorder, resolveAt, sectionRef, clear]);

	const handleDragOver = (event: DragEvent<HTMLElement>) => {
		if (!enabled || !reorder || !isWorkConversationDrag(event.nativeEvent)) {
			return;
		}
		hoveringRef.current = true;
		const key = useWorkConversationStore.getState().dragged;
		const next = resolveAt(event.clientY, key);
		setTarget((current) => (sameDropTarget(current, next) ? current : next));
		if (!next) return;
		event.preventDefault();
		event.dataTransfer.dropEffect = "move";
	};

	const draggingUnpinned =
		target !== null &&
		dragged !== null &&
		reorder?.rowByKey(dragged)?.agent?.pinned === undefined;

	return {
		target,
		/** Highlights the Pinned heading while dragging an outside/unpinned row into it. */
		headingOver: draggingUnpinned,
		// WebKit routes dragover reliably only when dragenter is also cancelled.
		onDragEnter: handleDragOver,
		onDragOver: handleDragOver,
		onDragLeave(event: DragEvent<HTMLElement>) {
			if (!enabled) return;
			if (dragLeftElement(event)) clear();
		},
		onDrop(event: DragEvent<HTMLElement>) {
			if (!enabled || !reorder) return;
			clear();
			const key = droppedWorkConversation(event.dataTransfer);
			if (key === undefined) return;
			const resolved = resolveAt(event.clientY, key);
			if (!resolved) return;
			const source = reorder.rowByKey(key);
			const anchor = shown.find((row) => row.key === resolved.anchorKey);
			if (!source?.agent || !anchor?.agent) return;
			event.preventDefault();
			const droppedUnpinnedAtTail =
				source.agent.pinned === undefined && resolved.slot === shown.length;
			reorder.onPlace(source, anchor, resolved.position);
			if (droppedUnpinnedAtTail) onExpandTruncated?.();
		},
	};
}

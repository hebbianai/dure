import { type RefObject, useEffect, useRef } from "react";
import {
	dragEdgeScrollSpeed,
	dragLeftArea,
	isWorkConversationDrag,
} from "@/lib/work/workConversationDrag";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

const MAX_FRAME_SECONDS = 0.05;

/** Auto-scrolls a Work sidebar scroll viewport while a Work conversation row
 * is dragged near its top or bottom edge, stopping immediately on leave, drop,
 * drag end, or reaching the scroll limit. */
export function useDragEdgeScroll(
	viewportRef: RefObject<HTMLElement | null>,
	onScrolled?: (clientY: number) => void,
): void {
	const dragged = useWorkConversationStore((state) => state.dragged);
	const onScrolledRef = useRef(onScrolled);
	onScrolledRef.current = onScrolled;

	useEffect(() => {
		if (dragged === null) return;
		const viewport = viewportRef.current;
		if (!viewport) return;

		let rafId: number | null = null;
		let lastFrameMs: number | null = null;
		let activeClientY: number | null = null;

		const stop = () => {
			if (rafId !== null) {
				cancelAnimationFrame(rafId);
				rafId = null;
			}
			lastFrameMs = null;
			activeClientY = null;
		};

		const step = (nowMs: number) => {
			rafId = null;
			if (activeClientY === null) return;
			const rect = viewport.getBoundingClientRect();
			const speed = dragEdgeScrollSpeed({
				clientY: activeClientY,
				top: rect.top,
				bottom: rect.bottom,
				scrollTop: viewport.scrollTop,
				scrollHeight: viewport.scrollHeight,
				clientHeight: viewport.clientHeight,
			});
			if (speed === 0) {
				lastFrameMs = null;
				return;
			}
			const dtSec =
				lastFrameMs === null
					? 1 / 60
					: Math.min(MAX_FRAME_SECONDS, Math.max(0, (nowMs - lastFrameMs) / 1000));
			lastFrameMs = nowMs;
			const before = viewport.scrollTop;
			viewport.scrollTop = before + speed * dtSec;
			if (viewport.scrollTop !== before) {
				onScrolledRef.current?.(activeClientY);
			}
			rafId = requestAnimationFrame(step);
		};

		const onDragOver = (event: DragEvent) => {
			if (!isWorkConversationDrag(event)) return;
			const rect = viewport.getBoundingClientRect();
			const speed = dragEdgeScrollSpeed({
				clientY: event.clientY,
				top: rect.top,
				bottom: rect.bottom,
				scrollTop: viewport.scrollTop,
				scrollHeight: viewport.scrollHeight,
				clientHeight: viewport.clientHeight,
			});
			if (speed === 0) {
				stop();
				return;
			}
			activeClientY = event.clientY;
			if (rafId === null) {
				lastFrameMs = null;
				rafId = requestAnimationFrame(step);
			}
		};

		const onDragLeave = (event: DragEvent) => {
			if (
				event.relatedTarget instanceof Node &&
				viewport.contains(event.relatedTarget)
			) {
				return;
			}
			if (
				dragLeftArea({
					clientX: event.clientX,
					clientY: event.clientY,
					currentTarget: viewport,
				})
			) {
				stop();
			}
		};

		viewport.addEventListener("dragover", onDragOver);
		viewport.addEventListener("dragleave", onDragLeave);
		viewport.addEventListener("drop", stop);
		window.addEventListener("dragend", stop, true);
		return () => {
			stop();
			viewport.removeEventListener("dragover", onDragOver);
			viewport.removeEventListener("dragleave", onDragLeave);
			viewport.removeEventListener("drop", stop);
			window.removeEventListener("dragend", stop, true);
		};
	}, [dragged, viewportRef]);
}

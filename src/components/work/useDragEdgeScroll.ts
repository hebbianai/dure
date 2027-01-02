import { type RefObject, useEffect, useRef } from "react";
import {
	dragEdgeScrollSpeed,
	dragLeftElement,
	isWorkConversationDrag,
} from "@/lib/work/workConversationDrag";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

const MAX_FRAME_SECONDS = 0.05;

/** Auto-scrolls a Work sidebar scroll viewport while a Work conversation row
 * is dragged near its top or bottom edge, accumulating sub-pixel motion so
 * 120Hz/144Hz displays scroll symmetrically and stopping on leave, drop,
 * drag end, or reaching a scroll limit. */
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
		let carry = 0;
		let lastDirection = 0;

		const stop = () => {
			if (rafId !== null) {
				cancelAnimationFrame(rafId);
				rafId = null;
			}
			lastFrameMs = null;
			activeClientY = null;
			carry = 0;
			lastDirection = 0;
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
				carry = 0;
				lastDirection = 0;
				return;
			}
			const direction = Math.sign(speed);
			if (direction !== lastDirection) {
				carry = 0;
				lastDirection = direction;
			}
			const dtSec =
				lastFrameMs === null
					? 1 / 60
					: Math.min(MAX_FRAME_SECONDS, Math.max(0, (nowMs - lastFrameMs) / 1000));
			lastFrameMs = nowMs;
			carry += speed * dtSec;
			const delta = Math.trunc(carry);
			if (delta !== 0) {
				carry -= delta;
				const before = viewport.scrollTop;
				viewport.scrollTop = before + delta;
				if (viewport.scrollTop === before) {
					// Browser clamped scrollTop at its real edge; stop spinning.
					lastFrameMs = null;
					carry = 0;
					lastDirection = 0;
					return;
				}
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
				dragLeftElement({
					clientX: event.clientX,
					clientY: event.clientY,
					relatedTarget: event.relatedTarget,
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

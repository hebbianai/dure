import { type ReactNode, useId, useLayoutEffect, useRef, useState } from "react";
import { Titled } from "@/components/ui/tooltip";
import { t } from "@/lib/i18n";
import { isUnclaimedEscape } from "@/lib/ui/unclaimedEscape";
import { OPEN_MIN_WIDTH_PX } from "@/lib/work/openConversations";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { clampPanelWidth } from "@/lib/workspace/panelResize";

// Keep the header's 19rem minimum and the previous automatic width.
const MIN_WIDTH = 304;

export function WorkSideFrame({ rowKey, onClose, children }: {
	rowKey?: string;
	onClose(): void;
	children: ReactNode;
}) {
	const id = useId();
	const panel = useRef<HTMLElement>(null);
	const drag = useRef<{ pointer: number; x: number; width: number } | null>(null);
	const preferred = useWorkSideStore((state) => rowKey ? state.widthByRow.get(rowKey) : undefined);
	const [room, setRoom] = useState(0);
	const [preview, setPreview] = useState<number>();
	useLayoutEffect(() => {
		const column = panel.current?.parentElement;
		if (!column) return;
		const measure = () => setRoom(column.clientWidth);
		measure();
		const observer = new ResizeObserver(measure);
		observer.observe(column);
		return () => observer.disconnect();
	}, []);

	// Fit the current column without overwriting a wider choice from another layout.
	const bounds = { min: MIN_WIDTH, max: Math.max(MIN_WIDTH, room - OPEN_MIN_WIDTH_PX) };
	const requested = preview ?? preferred;
	const width = clampPanelWidth(requested ?? Math.min(448, room * 0.45), bounds);
	const save = (value?: number) => {
		if (rowKey) useWorkSideStore.getState().setWidth(rowKey, value);
	};
	const finish = () => {
		drag.current = null;
		setPreview(undefined);
	};
	const adjustable = rowKey && bounds.max > bounds.min;
	return (
		<aside
			id={id}
			ref={panel}
			data-slot="work-side"
			aria-label={t("work.side.label")}
			tabIndex={-1}
			onKeyDown={(event) => {
				if (!isUnclaimedEscape(event.nativeEvent)) return;
				event.preventDefault();
				if (drag.current) finish();
				else onClose();
			}}
			// CSS fits the panel during a window resize, before the observer runs.
			style={{
				width: requested ?? "min(45%, 448px)",
				minWidth: MIN_WIDTH,
				maxWidth: `calc(100% - ${OPEN_MIN_WIDTH_PX}px)`,
			}}
			className="relative flex min-h-0 shrink-0 flex-col border-l border-glass-hairline outline-none"
		>
			{adjustable && (
				<Titled title={t("work.side.resize")}>
					<div
						role="separator"
						tabIndex={0}
						aria-controls={id}
						aria-label={t("work.side.label")}
						aria-orientation="vertical"
						aria-valuemin={bounds.min}
						aria-valuemax={bounds.max}
						aria-valuenow={width}
						className="group/divider absolute inset-y-0 -left-1.5 z-10 flex w-3 touch-none cursor-col-resize items-center justify-center outline-none select-none"
						onPointerDown={(event) => {
							if (event.button !== 0 || !event.isPrimary) return;
							event.preventDefault();
							event.currentTarget.focus({ preventScroll: true });
							event.currentTarget.setPointerCapture(event.pointerId);
							drag.current = { pointer: event.pointerId, x: event.clientX, width };
						}}
						onPointerMove={(event) => {
							const start = drag.current;
							if (start?.pointer === event.pointerId) {
								setPreview(clampPanelWidth(start.width + start.x - event.clientX, bounds));
							}
						}}
						onPointerUp={(event) => {
							const start = drag.current;
							if (start?.pointer !== event.pointerId) return;
							if (start.x !== event.clientX) save(clampPanelWidth(start.width + start.x - event.clientX, bounds));
							finish();
						}}
						onLostPointerCapture={finish}
						onDoubleClick={() => save()}
						onKeyDown={(event) => {
							if (event.altKey || event.metaKey || event.ctrlKey) return;
							const step = event.shiftKey ? 64 : 16;
							switch (event.key) {
								case "ArrowLeft": save(clampPanelWidth(width + step, bounds)); break;
								case "ArrowRight": save(clampPanelWidth(width - step, bounds)); break;
								case "Home": save(bounds.min); break;
								case "End": save(bounds.max); break;
								case "Enter": save(); break;
								default: return;
							}
							event.preventDefault();
							event.stopPropagation();
						}}
					>
						<span className="pointer-events-none h-9 w-1 rounded-full bg-muted-foreground opacity-0 transition-opacity group-hover/divider:opacity-50 group-focus-visible/divider:bg-ring group-focus-visible/divider:opacity-100 group-active/divider:bg-ring group-active/divider:opacity-100 motion-reduce:transition-none" />
					</div>
				</Titled>
			)}
			{children}
		</aside>
	);
}

import { type HTMLAttributes, useId, useLayoutEffect, useRef, useState } from "react";
import { Titled } from "@/components/ui/tooltip";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { clampPanelWidth, type PanelWidthBounds } from "@/lib/workspace/panelResize";

/** A panel in a horizontal split. Its owner chooses the bounds and saves
 * completed changes only. Reset returns the choice to that owner. */
export function ResizablePanel({
	as: Tag = "div", side, label, preferred, layout, onWidth, children, className, ...props
}: HTMLAttributes<HTMLElement> & {
	as?: "div" | "aside";
	side: "left" | "right";
	label: string;
	preferred?: number;
	layout(room: number): PanelWidthBounds & { initial: number };
	onWidth?: (width: number | undefined) => void;
}) {
	const id = useId();
	const panel = useRef<HTMLElement>(null);
	const drag = useRef<{ pointer: number; x: number; width: number } | null>(null);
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
	const bounds = layout(room);
	const requested = preview ?? preferred;
	const width = clampPanelWidth(requested ?? bounds.initial, bounds);
	const direction = side === "left" ? 1 : -1;
	const draggedWidth = (start: { width: number; x: number }, x: number) =>
		clampPanelWidth(start.width + direction * (x - start.x), bounds);
	const finish = () => {
		drag.current = null;
		setPreview(undefined);
	};
	return (
		<Tag
			{...props}
			id={id}
			ref={(node) => { panel.current = node; }}
			style={{ ...props.style, width: requested ?? bounds.initial }}
			className={cn("relative min-h-0 shrink-0", className)}
		>
			{onWidth && bounds.max > bounds.min && (
				<Titled title={t("common.resizePanel")}>
					<div
						role="separator"
						tabIndex={0}
						aria-controls={id}
						aria-label={label}
						aria-orientation="vertical"
						aria-valuemin={bounds.min}
						aria-valuemax={bounds.max}
						aria-valuenow={width}
						className={cn(
							"group/divider absolute inset-y-0 z-10 flex w-3 touch-none cursor-col-resize items-center justify-center outline-none select-none",
							side === "left" ? "-right-1.5" : "-left-1.5",
						)}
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
								setPreview(draggedWidth(start, event.clientX));
							}
						}}
						onPointerUp={(event) => {
							const start = drag.current;
							if (start?.pointer !== event.pointerId) return;
							if (start.x !== event.clientX) onWidth(draggedWidth(start, event.clientX));
							finish();
						}}
						onLostPointerCapture={finish}
						onDoubleClick={() => onWidth(undefined)}
						onKeyDown={(event) => {
							if (event.altKey || event.metaKey || event.ctrlKey) return;
							const step = direction * (event.shiftKey ? 64 : 16);
							// Our tooltip can already have handled Escape on this grip.
							if (drag.current && event.key === "Escape" && !event.nativeEvent.isComposing) {
								event.preventDefault();
								event.stopPropagation();
								finish();
								return;
							}
							switch (event.key) {
								case "ArrowLeft": onWidth(clampPanelWidth(width - step, bounds)); break;
								case "ArrowRight": onWidth(clampPanelWidth(width + step, bounds)); break;
								case "Home": onWidth(bounds.min); break;
								case "End": onWidth(bounds.max); break;
								case "Enter": onWidth(undefined); break;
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
		</Tag>
	);
}

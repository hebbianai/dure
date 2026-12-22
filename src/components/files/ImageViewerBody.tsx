// 이미지 pane 본문 — 줌/팬. 판정은 src/lib/imageZoom.ts (VS Code 관례:
// ⌘/Ctrl+휠·핀치 줌, 일반 휠 팬, 더블클릭 맞춤↔100%, 버튼 이산 스텝).
import { Maximize, ZoomIn, ZoomOut } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { IconButton } from "@/components/ui/icon-button";
import { Titled } from "@/components/ui/tooltip";
import { t } from "@/lib/i18n";
import {
	clampZoom,
	stepZoom,
	wheelZoom,
	type ZoomAnchor,
	zoomScrollAnchor,
	zoomScrollTarget,
} from "@/lib/files/imageZoom";

/** "fit"이면 컨테이너 맞춤(기본), 숫자면 원본 대비 배율. */
type ZoomState = "fit" | number;

function ToolbarButton({
	label,
	onClick,
	children,
}: {
	label: string;
	onClick: () => void;
	children: React.ReactNode;
}) {
	return (
		// Pixel-preserving overrides: 4px corners + glass hover on the glass tray.
		<IconButton
			className="rounded hover:bg-glass-tint-hover"
			title={label}
			onClick={onClick}
		>
			{children}
		</IconButton>
	);
}

export function ImageViewerBody({ src, name }: { src: string; name: string }) {
	const containerRef = useRef<HTMLDivElement>(null);
	const imageRef = useRef<HTMLImageElement>(null);
	const pendingAnchorRef = useRef<ZoomAnchor | null>(null);
	const [zoom, setZoom] = useState<ZoomState>("fit");
	const [natural, setNatural] = useState<{ w: number; h: number }>();

	/** The scale the picture shows at now, so a zoom from fit starts where
	 * the picture is. In fit it is the picture's laid-out width over its
	 * own: what the CSS fitted, padding and all, never larger than 1. */
	const currentScale = () => {
		if (typeof zoom === "number") return zoom;
		const shown = imageRef.current?.clientWidth;
		if (!shown || !natural?.w) return 1;
		return shown / natural.w;
	};

	const applyZoom = (next: ZoomState | ((previous: ZoomState) => ZoomState)) => {
		setZoom((previous) => {
			const resolved = typeof next === "function" ? next(previous) : next;
			const container = containerRef.current;
			if (typeof resolved === "number" && container) {
				pendingAnchorRef.current = zoomScrollAnchor(
					container,
					typeof previous === "number",
				);
			} else {
				pendingAnchorRef.current = null;
			}
			return resolved;
		});
	};

	// React의 위임 wheel 리스너는 preventDefault를 보장하지 않는다 —
	// 핀치 줌이 페이지 줌으로 새지 않게 non-passive로 직접 단다.
	useEffect(() => {
		const container = containerRef.current;
		if (!container) return;
		const onWheel = (event: WheelEvent) => {
			if (!(event.ctrlKey || event.metaKey)) return;
			event.preventDefault();
			applyZoom((previous) => {
				const base =
					typeof previous === "number" ? previous : currentScale();
				return wheelZoom(base, event.deltaY);
			});
		};
		container.addEventListener("wheel", onWheel, { passive: false });
		return () => container.removeEventListener("wheel", onWheel);
	});

	const zoomed = typeof zoom === "number";
	const percent = Math.round(currentScale() * 100);

	useLayoutEffect(() => {
		const container = containerRef.current;
		const anchor = pendingAnchorRef.current;
		if (!zoomed || !container || !anchor) return;
		pendingAnchorRef.current = null;
		const target = zoomScrollTarget(container, anchor);
		container.scrollLeft = target.scrollLeft;
		container.scrollTop = target.scrollTop;
	}, [zoom, zoomed, natural]);

	return (
		<div className="relative h-full">
			<div
				ref={containerRef}
				className={
					zoomed
						? // Flex + m-auto on the img centers the picture while smaller
							// than the viewport and collapses to 0 on overflowing axes so
							// top/left edges stay scrollable without clipping.
							"flex h-full overflow-auto p-4 in-data-[slot=dialog-content]:px-14 in-data-[slot=dialog-content]:py-10"
						: // In a dialog the fitted picture keeps clear of the dialog's
							// controls: 40px from the close button above and the zoom
							// tray below (#3104), 56px from the margins that step to
							// the next picture (#3114).
							"flex h-full items-center justify-center overflow-hidden p-4 in-data-[slot=dialog-content]:px-14 in-data-[slot=dialog-content]:py-10"
				}
				onDoubleClick={() => applyZoom((previous) => (previous === "fit" ? 1 : "fit"))}
			>
				<img
					ref={imageRef}
					src={src}
					alt={name}
					draggable={false}
					onLoad={(event) => {
						const img = event.currentTarget;
						setNatural({ w: img.naturalWidth, h: img.naturalHeight });
					}}
					className={zoomed ? "m-auto max-w-none shrink-0" : "max-h-full max-w-full object-contain"}
					style={
						zoomed && natural
							? { width: natural.w * clampZoom(zoom), height: natural.h * clampZoom(zoom) }
							: undefined
					}
				/>
			</div>
			<div className="absolute right-2 bottom-2 flex items-center gap-0.5 rounded-md border border-glass-pane-border bg-glass-pane/(--glass-toolbar-alpha) px-1 py-0.5 shadow-pane-light backdrop-blur">
				<ToolbarButton
					label={t("panels.imageViewer.zoomOut")}
					onClick={() => applyZoom(stepZoom(currentScale(), -1))}
				>
					<ZoomOut className="size-3.5" />
				</ToolbarButton>
				<Titled title={t("panels.imageViewer.actualSize")}>
					<button
						type="button"
						className="min-w-11 rounded px-1 text-center text-[10px] tabular-nums text-muted-foreground hover:bg-glass-tint-hover hover:text-foreground"
						onClick={() => applyZoom(1)}
					>
						{percent}%
					</button>
				</Titled>
				<ToolbarButton
					label={t("panels.imageViewer.zoomIn")}
					onClick={() => applyZoom(stepZoom(currentScale(), 1))}
				>
					<ZoomIn className="size-3.5" />
				</ToolbarButton>
				<ToolbarButton label={t("panels.imageViewer.fitToWindow")} onClick={() => applyZoom("fit")}>
					<Maximize className="size-3.5" />
				</ToolbarButton>
			</div>
		</div>
	);
}

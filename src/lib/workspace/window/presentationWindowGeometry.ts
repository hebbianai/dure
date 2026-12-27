import {
	logicalWorkArea,
	type MonitorReading,
} from "@/lib/workspace/window/logicalWorkArea";

/** Share of the display's work area a new presentation window covers. */
const PRESENTATION_WORK_AREA_SHARE = 0.9;
const FALLBACK_SIZE = { width: 1280, height: 860 } as const;

export const PRESENTATION_WINDOW_MIN_SIZE = {
	minWidth: 480,
	minHeight: 360,
} as const;

export type PresentationWindowGeometry =
	| { width: number; height: number; x: number; y: number }
	| { width: number; height: number; center: true };

/**
 * Logical frame for a new presentation window: most of the given display's
 * work area (physical pixels), centred on it. Without a usable display the
 * window keeps a large fixed size and the OS centres it.
 */
export function presentationWindowGeometry(
	monitor: MonitorReading | null | undefined,
): PresentationWindowGeometry {
	const area = logicalWorkArea(monitor);
	if (!area) return { ...FALLBACK_SIZE, center: true };
	const width = Math.round(
		Math.max(
			Math.min(PRESENTATION_WINDOW_MIN_SIZE.minWidth, area.width),
			area.width * PRESENTATION_WORK_AREA_SHARE,
		),
	);
	const height = Math.round(
		Math.max(
			Math.min(PRESENTATION_WINDOW_MIN_SIZE.minHeight, area.height),
			area.height * PRESENTATION_WORK_AREA_SHARE,
		),
	);
	return {
		width,
		height,
		x: Math.round(area.x + (area.width - width) / 2),
		y: Math.round(area.y + (area.height - height) / 2),
	};
}

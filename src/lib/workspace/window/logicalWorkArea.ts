/** A display as the window system reports it: its scale factor, and its work
 *  area in physical pixels. */
export interface MonitorReading {
	scaleFactor: number;
	workArea: {
		position: { x: number; y: number };
		size: { width: number; height: number };
	};
}

/** A rectangle in logical pixels. */
export interface LogicalArea {
	x: number;
	y: number;
	width: number;
	height: number;
}

/** A display's work area in logical pixels, or none for a display whose scale
 *  or work area cannot be used. */
export function logicalWorkArea(
	monitor: MonitorReading | null | undefined,
): LogicalArea | null {
	const scale = monitor?.scaleFactor;
	const area = monitor?.workArea;
	if (
		!area ||
		!scale ||
		!Number.isFinite(scale) ||
		scale <= 0 ||
		!(area.size.width > 0) ||
		!(area.size.height > 0)
	) {
		return null;
	}
	return {
		x: area.position.x / scale,
		y: area.position.y / scale,
		width: area.size.width / scale,
		height: area.size.height / scale,
	};
}

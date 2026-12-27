// The size and place a window was left at, by window label, so a window that
// comes back opens where the person put it. Losing this only changes where a
// window opens, so it lives in presentation storage.

import { inDurableTurn } from "@/lib/persistence/durableWriteCoordinator";
import {
	readPresentationItem,
	writePresentationItem,
} from "@/lib/persistence/windowPresentationStorage";
import {
	type LogicalArea,
	logicalWorkArea,
	type MonitorReading,
} from "@/lib/workspace/window/logicalWorkArea";

const WINDOW_FRAMES_STORAGE_KEY = "dure-window-frames";

/** A window is taken hold of by its top strip. An area shows a window when it
 *  shows this much of that strip, in logical pixels. */
const TOP_STRIP_HEIGHT = 24;
const GRIP = { width: 120, height: 12 } as const;

/** A window's outer position and inner size in logical pixels, and whether it
 *  was maximized; the position and size are then the ones it goes back to. A
 *  window is created with these, which takes the position a window reports
 *  and the one it is created at to be the same corner. A pane window's are;
 *  see to it before another kind of window is saved. */
export interface WindowFrame {
	x: number;
	y: number;
	width: number;
	height: number;
	maximized?: boolean;
}

/** What a window reports about itself; its position and size in physical
 *  pixels. */
export interface WindowFrameReading {
	position: { x: number; y: number };
	size: { width: number; height: number };
	scaleFactor: number;
	maximized: boolean;
	fullscreen: boolean;
	minimized: boolean;
}

const finite = (value: unknown): value is number =>
	typeof value === "number" && Number.isFinite(value);

/** The frame a stored or given value holds, or none. */
function frameFrom(value: unknown): WindowFrame | null {
	if (!value || typeof value !== "object") return null;
	const { x, y, width, height, maximized } = value as Record<string, unknown>;
	if (!finite(x) || !finite(y) || !finite(width) || !finite(height)) return null;
	if (width <= 0 || height <= 0) return null;
	return maximized === true
		? { x, y, width, height, maximized }
		: { x, y, width, height };
}

/**
 * The frame to save for a window that reports `reading`, or none to keep
 * what is saved. Full screen and minimized are not ways a window comes back,
 * so they change nothing. A maximized window fills a display: it keeps the
 * frame saved before when the middle of that lies on this display, and
 * otherwise gets one of that size in the middle of it, so that it comes back
 * maximized here.
 */
export function windowFrameToSave(
	reading: WindowFrameReading,
	saved: WindowFrame | null,
): WindowFrame | null {
	if (reading.fullscreen || reading.minimized) return null;
	const scale = reading.scaleFactor;
	// Not rounded: at a scale such as 1.5 a whole logical pixel is not a
	// whole physical one, and the window would come back a pixel off. A
	// scale that is no scale makes no frame.
	const read = frameFrom({
		x: reading.position.x / scale,
		y: reading.position.y / scale,
		width: reading.size.width / scale,
		height: reading.size.height / scale,
	});
	if (!reading.maximized) return read;
	if (!read || !saved) return null;
	const middle = { x: saved.x + saved.width / 2, y: saved.y + saved.height / 2 };
	const here =
		middle.x >= read.x &&
		middle.x < read.x + read.width &&
		middle.y >= read.y &&
		middle.y < read.y + read.height;
	if (here) return { ...saved, maximized: true };
	const width = Math.min(saved.width, read.width);
	const height = Math.min(saved.height, read.height);
	return {
		x: read.x + (read.width - width) / 2,
		y: read.y + (read.height - height) / 2,
		width,
		height,
		maximized: true,
	};
}

/** The saved frames by label; anything malformed reads as none. */
function savedFrames(storage: Storage | undefined): Record<string, WindowFrame> {
	const raw = readPresentationItem(storage, WINDOW_FRAMES_STORAGE_KEY);
	if (!raw) return {};
	try {
		const parsed: unknown = JSON.parse(raw);
		if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
		return Object.fromEntries(
			Object.entries(parsed).flatMap(([label, value]) => {
				const frame = frameFrom(value);
				return frame ? [[label, frame]] : [];
			}),
		);
	} catch {
		return {};
	}
}

export function savedWindowFrame(
	storage: Storage | undefined,
	label: string,
): WindowFrame | null {
	// A label may also name something every object has, which is no frame.
	return frameFrom(savedFrames(storage)[label]);
}

/** Saves how one window was left, from what it reports now. */
export const rememberWindowFrame = inDurableTurn(WINDOW_FRAMES_STORAGE_KEY, (
	storage: Storage | undefined,
	label: string,
	reading: WindowFrameReading,
): void => {
	if (!storage || !label) return;
	const frames = savedFrames(storage);
	const frame = windowFrameToSave(reading, frameFrom(frames[label]));
	if (!frame) return;
	writePresentationItem(
		storage,
		WINDOW_FRAMES_STORAGE_KEY,
		JSON.stringify({ ...frames, [label]: frame }),
	);
});

/** Drops the saved frame of each window whose label `gone` names. */
export const forgetWindowFrames = inDurableTurn(WINDOW_FRAMES_STORAGE_KEY, (
	storage: Storage | undefined,
	gone: (label: string) => boolean,
): void => {
	if (!storage) return;
	const frames = Object.entries(savedFrames(storage));
	const kept = frames.filter(([label]) => !gone(label));
	if (kept.length === frames.length) return;
	writePresentationItem(
		storage,
		WINDOW_FRAMES_STORAGE_KEY,
		JSON.stringify(Object.fromEntries(kept)),
	);
});

/** Whether the area shows enough of the frame's top strip to see the window
 *  and move it. */
function showsTopOf(area: LogicalArea, frame: WindowFrame): boolean {
	const wide =
		Math.min(frame.x + frame.width, area.x + area.width) -
		Math.max(frame.x, area.x);
	const high =
		Math.min(frame.y + TOP_STRIP_HEIGHT, area.y + area.height) -
		Math.max(frame.y, area.y);
	return wide >= Math.min(GRIP.width, frame.width) && high >= GRIP.height;
}

/**
 * Creation options that put a window back as it was left; none when nothing
 * was saved. The saved frame is used when a display still shows the window's
 * top strip there. Otherwise the system places the window, at the saved size
 * made to fit every display.
 *
 * `sharedLogicalSpace` says that the displays share one logical coordinate
 * space whatever their scale factors, as on macOS and Linux. Elsewhere a
 * logical position means another place on a display of another scale, so with
 * such displays only the size is used.
 */
export function windowFrameOptions(
	saved: WindowFrame | null,
	monitors: readonly MonitorReading[],
	{ sharedLogicalSpace }: { sharedLogicalSpace: boolean },
): Partial<WindowFrame> {
	if (!saved) return {};
	const displays = monitors.flatMap((monitor) => {
		const area = logicalWorkArea(monitor);
		return area ? [{ area, scale: monitor.scaleFactor }] : [];
	});
	const oneSpace =
		sharedLogicalSpace ||
		displays.every(({ scale }) => scale === displays[0].scale);
	if (oneSpace && displays.some(({ area }) => showsTopOf(area, saved))) return saved;
	return {
		width: Math.min(saved.width, ...displays.map(({ area }) => area.width)),
		height: Math.min(saved.height, ...displays.map(({ area }) => area.height)),
		...(saved.maximized && { maximized: true }),
	};
}

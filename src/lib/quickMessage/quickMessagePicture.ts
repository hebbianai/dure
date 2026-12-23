// The quick message box's picture (#3098): one press of its picture button
// takes what the person was looking at, the window in front under the box or
// the box's display, and puts it in the draft as a file. The native side
// takes it (quick_message/capture.rs); this reads what it answers, names the
// file, says what the box shows where none was taken, and keeps a small
// picture of each image file the box took in, for its file row.
import { type DroppedFilePayload, draftFileBytes } from "@/lib/files/externalFileDrop";

/** What a press takes: the window in front, by its app's name (empty where
 * the system gives none), or the display the box is on. */
export type QuickPictureOf = { kind: "window"; app: string } | { kind: "screen" };

/** A picture as the native side hands it over: a PNG, with its size in
 * physical pixels. */
export interface QuickPicture {
	pngB64: string;
	width: number;
	height: number;
	of: QuickPictureOf;
}

/** Why no picture was taken, which is also the line the box shows for it:
 * the system has not asked the person yet, and the box says that it will and
 * what for; it has, and has not allowed the app to see other apps' windows,
 * and the box says where the person turns that on; or the taking failed. */
export type QuickPictureRefusal = "notAsked" | "notAllowed" | "failed";

export function readQuickPictureOf(payload: unknown): QuickPictureOf | null {
	if (typeof payload !== "object" || payload === null) return null;
	const { kind, app } = payload as Record<string, unknown>;
	if (kind === "screen") return { kind };
	if (kind === "window" && typeof app === "string") return { kind, app };
	return null;
}

export function readQuickPicture(payload: unknown): QuickPicture | null {
	if (typeof payload !== "object" || payload === null) return null;
	const { pngB64, width, height, of } = payload as Record<string, unknown>;
	const what = readQuickPictureOf(of);
	if (typeof pngB64 !== "string" || pngB64 === "" || !what) return null;
	if (!Number.isSafeInteger(width) || !Number.isSafeInteger(height)) return null;
	if ((width as number) <= 0 || (height as number) <= 0) return null;
	return { pngB64, width: width as number, height: height as number, of: what };
}

/** What the native side's refusal means. It says a missing permission in
 * the words the feedback dialog's capture uses, and whether the system has
 * asked the person since the app started: only the native side knows. */
export function quickPictureRefusal(error: unknown): QuickPictureRefusal {
	if (error === "screen_recording_not_asked") return "notAsked";
	return error === "screen_recording_permission" ? "notAllowed" : "failed";
}

const two = (value: number) => String(value).padStart(2, "0");

/** The picture's file name, by when it was taken, in the person's own time:
 * `screen-2026-12-23-174012.png`. No spaces: a terminal agent gets the
 * file's path in its prompt. */
function quickPictureFileName(at: Date): string {
	const day = `${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())}`;
	return `screen-${day}-${two(at.getHours())}${two(at.getMinutes())}${two(at.getSeconds())}.png`;
}

/** The picture as the file the draft takes, read already, the way the box
 * keeps one it read in. */
export function quickPictureFile(
	picture: QuickPicture,
	at: Date,
): DroppedFilePayload & { mediaType: string; bytes: number } {
	const file = { fileName: quickPictureFileName(at), dataB64: picture.pngB64 };
	return { ...file, mediaType: "image/png", bytes: draftFileBytes(file) };
}

/** What the box asks of the system for its picture. Nothing here asks the
 * person anything but `ask`, which the box calls only at their press. */
export interface QuickPicturePort {
	/** What a press would take now, or null where this system takes none. */
	target(): Promise<QuickPictureOf | null>;
	/** Takes it, or says why not. */
	take(): Promise<QuickPicture | QuickPictureRefusal>;
	/** Has the system ask the person to allow it, which it does at most once.
	 * Whether it had allowed it already. */
	ask(): Promise<boolean>;
	/** Opens the system's settings where the person allows it. */
	openSettings(): void;
}

/** The kinds of image the box's page can draw small. */
const DRAWN = new Set(["image/png", "image/jpeg", "image/gif", "image/webp"]);
/** The small picture's long side, in pixels: twice what the file row shows. */
const SMALL_EDGE = 256;

/** A small picture of an image file, as a `data:` URL, or none where the
 * page cannot draw one: the file then shows by its name, as any file. */
export async function smallPicture(dataB64: string, mediaType: string): Promise<string | undefined> {
	if (!DRAWN.has(mediaType) || typeof document === "undefined") return undefined;
	const image = new Image();
	if (typeof image.decode !== "function") return undefined;
	image.src = `data:${mediaType};base64,${dataB64}`;
	try {
		await image.decode();
	} catch {
		return undefined;
	}
	const long = Math.max(image.naturalWidth, image.naturalHeight);
	if (long <= 0) return undefined;
	const scale = Math.min(1, SMALL_EDGE / long);
	const canvas = document.createElement("canvas");
	canvas.width = Math.max(1, Math.round(image.naturalWidth * scale));
	canvas.height = Math.max(1, Math.round(image.naturalHeight * scale));
	const context = canvas.getContext("2d");
	if (!context) return undefined;
	context.imageSmoothingQuality = "high";
	context.drawImage(image, 0, 0, canvas.width, canvas.height);
	return canvas.toDataURL("image/png");
}

/** How many small pictures the box keeps: more than the files of a few
 * drafts. They are a few kilobytes each. */
const KEPT = 24;

/** The small pictures of the image files the box took in, by the file's id,
 * for as long as its page lives: a draft's file keeps its picture from one
 * showing of the box to the next. A file the main window took in some other
 * way has none, and shows by its name. */
interface QuickPictures {
	/** Counts its changes, for a view that follows it. */
	version(): number;
	of(id: string): string | undefined;
	keep(id: string, picture: string): void;
	drop(id: string): void;
	subscribe(changed: () => void): () => void;
}

function quickPictures(): QuickPictures {
	const kept = new Map<string, string>();
	const listeners = new Set<() => void>();
	let version = 0;
	const tell = () => {
		version += 1;
		for (const changed of listeners) changed();
	};
	return {
		version: () => version,
		of: (id) => kept.get(id),
		keep(id, picture) {
			kept.delete(id);
			kept.set(id, picture);
			// The oldest go first: a `Map` keeps the order its keys came in.
			for (const oldest of kept.keys()) {
				if (kept.size <= KEPT) break;
				kept.delete(oldest);
			}
			tell();
		},
		drop(id) {
			if (kept.delete(id)) tell();
		},
		subscribe(changed) {
			listeners.add(changed);
			return () => listeners.delete(changed);
		},
	};
}

/** The box's own: one page, one box. */
export const boxPictures = quickPictures();

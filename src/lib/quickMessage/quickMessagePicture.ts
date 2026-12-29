// The quick message box's picture (#3098): one press of its picture button
// takes what the person was looking at, the window in front under the box or
// the box's display, and puts it in the draft as a file. The native side
// takes it (quick_message/capture.rs); this reads what it answers, names the
// file, says what the box shows where none was taken, and keeps a small
// picture of each image file the box took in, for its file row.
import {
	createSmallPictureCache,
	smallPicture,
} from "@/lib/files/draftAttachmentPictures";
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

export { smallPicture };

/** The box's own: one page, one box. */
export const boxPictures = createSmallPictureCache();

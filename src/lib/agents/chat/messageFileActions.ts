// What Save and the "…" menu do for a message's picture or file (#3114),
// through the app's own save dialog, writer, share sheet and file manager.
import { save } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { pictureFileName } from "@/lib/agents/chat/pictureViewer";
import type { InlineImage } from "@/lib/ipc";
import { readFile } from "@/lib/ipc/files";
import { saveFileAs, saveTempFiles } from "@/lib/ipc/system";
import { base64ToBytes, bytesToBase64 } from "@/lib/platform/base64";
import { shareFileAtPointer } from "@/lib/platform/share";

/** Where a picture comes from, as its actions need it. */
export interface PictureOrigin {
	fileName?: string;
	pasteId?: number;
	/** Its file on this computer, when it is one. */
	path?: string;
}

/** Asks where to save a file named `name`, and writes the bytes the message
 * carries there. False when the person cancelled. */
export async function saveMessageFile(name: string, dataB64: string): Promise<boolean> {
	const extension = /\.([a-z0-9]{2,5})$/i.exec(name)?.[1];
	const path = await save({
		defaultPath: name,
		...(extension ? { filters: [{ name: extension.toUpperCase(), extensions: [extension] }] } : {}),
	});
	if (!path) return false;
	await saveFileAs(path, dataB64);
	return true;
}

/** Saves a picture under its own name and format. */
export function savePicture(picture: PictureOrigin, image: InlineImage): Promise<boolean> {
	return saveMessageFile(pictureFileName(picture, image.mime), image.dataB64);
}

/** The picture as PNG, the one image type every clipboard takes. */
async function pngBlob(image: InlineImage): Promise<Blob> {
	const blob = new Blob([base64ToBytes(image.dataB64)], { type: image.mime });
	if (image.mime === "image/png") return blob;
	const bitmap = await createImageBitmap(blob);
	const canvas = document.createElement("canvas");
	canvas.width = bitmap.width;
	canvas.height = bitmap.height;
	canvas.getContext("2d")?.drawImage(bitmap, 0, 0);
	bitmap.close();
	return new Promise((resolve, reject) =>
		canvas.toBlob((png) => (png ? resolve(png) : reject(new Error("picture_not_encoded"))), "image/png"),
	);
}

/** Puts the picture on the clipboard through the WebView. The write starts
 * at once, inside the person's click or key, with the bytes to follow:
 * WebKit allows a clipboard write only there. */
export function copyPicture(image: Promise<InlineImage>): Promise<void> {
	return navigator.clipboard.write([new ClipboardItem({ "image/png": image.then(pngBlob) })]);
}

/** Opens the platform's share sheet on a file, by its path here or, when it
 * has none, on a copy of its bytes in a private temporary folder. */
export async function shareMessageFile(
	file: { path?: string; fileName: string },
	read: () => Promise<string>,
): Promise<void> {
	const path = file.path ?? (await saveTempFiles([{ fileName: file.fileName, dataB64: await read() }]))[0];
	if (path) await shareFileAtPointer(path);
}

/** Shares a picture under its own name and format. */
export function sharePicture(picture: PictureOrigin, image: InlineImage): Promise<void> {
	return shareMessageFile(
		{ path: picture.path, fileName: pictureFileName(picture, image.mime) },
		async () => image.dataB64,
	);
}

/** A file on this computer as base64, whole: a file past the reader's cap
 * is refused rather than saved cut short. */
export async function readLocalFileBytes(path: string): Promise<string> {
	const file = await readFile(path);
	if (file.truncated) throw new Error("message_file_too_large");
	return file.kind === "text" || file.kind === "markdown"
		? bytesToBase64(new TextEncoder().encode(file.content))
		: file.content;
}

/** Shows a file where it sits in the platform's file manager; only for one
 * that is a file here. */
export function revealMessageFile(path: string): Promise<void> {
	return revealItemInDir(path);
}

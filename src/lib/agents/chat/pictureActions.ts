// What the open picture's Save and "…" menu do (#3114), through the app's
// own save dialog, writer, share sheet and Finder reveal.
import { save } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { pictureFileName } from "@/lib/agents/chat/pictureViewer";
import type { InlineImage } from "@/lib/ipc";
import { saveFileAs, saveTempFiles } from "@/lib/ipc/system";
import { base64ToBytes } from "@/lib/platform/base64";
import { shareFileAtPointer } from "@/lib/platform/share";

/** Where a picture comes from, as its actions need it. */
export interface PictureOrigin {
	fileName?: string;
	pasteId?: number;
	/** Its file on this computer, when it is one. */
	path?: string;
}

/** Asks where to save it, under its own name and format, and writes the
 * bytes the message carries there. False when the person cancelled. */
export async function savePicture(picture: PictureOrigin, image: InlineImage): Promise<boolean> {
	const name = pictureFileName(picture, image.mime);
	const extension = /\.([a-z0-9]{2,5})$/i.exec(name)?.[1];
	const path = await save({
		defaultPath: name,
		...(extension ? { filters: [{ name: extension.toUpperCase(), extensions: [extension] }] } : {}),
	});
	if (!path) return false;
	await saveFileAs(path, image.dataB64);
	return true;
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

/** Opens the platform's share sheet on the picture's file, or on a copy in a
 * private temporary folder when it has none here. */
export async function sharePicture(picture: PictureOrigin, image: InlineImage): Promise<void> {
	const path =
		picture.path ??
		(await saveTempFiles([{ fileName: pictureFileName(picture, image.mime), dataB64: image.dataB64 }]))[0];
	if (path) await shareFileAtPointer(path);
}

/** Shows the picture's file in Finder; only for a picture that is a file
 * here. */
export function revealPicture(path: string): Promise<void> {
	return revealItemInDir(path);
}

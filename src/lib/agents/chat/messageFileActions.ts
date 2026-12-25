// What Save and the "…" menu do for a message's picture or file (#3114),
// through the app's own save dialog, writer, share sheet and file manager.
import { save } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { pictureFileName } from "@/lib/agents/chat/pictureViewer";
import type { InlineImage } from "@/lib/ipc";
import { copyFileAs, saveFileAs, saveTempFiles } from "@/lib/ipc/system";
import { base64ToBytes } from "@/lib/platform/base64";
import { shareFileAtPointer } from "@/lib/platform/share";

/** Where a picture comes from, as its actions need it. */
export interface PictureOrigin {
	fileName?: string;
	pasteId?: number;
	/** Its file on this computer, when it is one. */
	path?: string;
}

/** A message's file by its name, and where its bytes are: a file on this
 * computer, or a read of all of them, base64. */
export type NamedMessageFile = { fileName: string } & (
	| { path: string }
	| { path?: undefined; read(): Promise<string> }
);

/** Asks where to save a message's file, and puts its bytes there. A file on
 * this computer is copied as it is, without a read here. False when the
 * person cancelled. */
export async function saveMessageFile(file: NamedMessageFile): Promise<boolean> {
	const dataB64 = file.path === undefined ? await file.read() : undefined;
	const extension = /\.([a-z0-9]{2,5})$/i.exec(file.fileName)?.[1];
	const picked = await save({
		defaultPath: file.fileName,
		...(extension ? { filters: [{ name: extension.toUpperCase(), extensions: [extension] }] } : {}),
	});
	if (!picked) return false;
	if (file.path !== undefined) await copyFileAs(file.path, picked);
	else await saveFileAs(picked, dataB64 as string);
	return true;
}

/** Saves a picture under its own name and format. */
export function savePicture(picture: PictureOrigin, image: InlineImage): Promise<boolean> {
	return saveMessageFile({ fileName: pictureFileName(picture, image.mime), read: async () => image.dataB64 });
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
export async function shareMessageFile(file: NamedMessageFile): Promise<void> {
	const path = file.path ?? (await saveTempFiles([{ fileName: file.fileName, dataB64: await file.read() }]))[0];
	if (path) await shareFileAtPointer(path);
}

/** Shares a picture under its own name and format. */
export function sharePicture(picture: PictureOrigin, image: InlineImage): Promise<void> {
	const fileName = pictureFileName(picture, image.mime);
	return shareMessageFile(
		picture.path === undefined
			? { fileName, read: async () => image.dataB64 }
			: { fileName, path: picture.path },
	);
}

/** Shows a file where it sits in the platform's file manager; only for one
 * that is a file here. */
export function revealMessageFile(path: string): Promise<void> {
	return revealItemInDir(path);
}

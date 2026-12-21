// The open picture's rules (#3114): what a key asks of it, and the name it
// is saved under. The viewer itself is ChatMessageImages' MessagePictures.

/** What a key pressed in the open picture asks for. */
export type PictureViewerKey = "previous" | "next" | "save" | "copy";

interface PressedKey {
	key: string;
	metaKey: boolean;
	ctrlKey: boolean;
	altKey: boolean;
	shiftKey: boolean;
}

/** Left and Right step, the platform's command key with S saves and with C
 * copies the picture, unless the person has text selected to copy. Any
 * other combination is left to the page. */
export function pictureViewerKey(
	event: PressedKey,
	{ mac, textSelected }: { mac: boolean; textSelected: boolean },
): PictureViewerKey | null {
	const command = mac ? event.metaKey : event.ctrlKey;
	const other = mac ? event.ctrlKey : event.metaKey;
	if (event.altKey || event.shiftKey || other) return null;
	if (!command) {
		if (event.key === "ArrowLeft") return "previous";
		if (event.key === "ArrowRight") return "next";
		return null;
	}
	const key = event.key.toLowerCase();
	if (key === "s") return "save";
	if (key === "c" && !textSelected) return "copy";
	return null;
}

const EXTENSIONS: Readonly<Record<string, string>> = {
	"image/png": "png",
	"image/jpeg": "jpg",
	"image/gif": "gif",
	"image/webp": "webp",
};

/** The name a picture is saved under: its own, with the extension its type
 * has when the name has none; a pasted one is `image-3.png` for
 * `[Image #3]`, any other `image.png`. */
export function pictureFileName(
	{ fileName, pasteId }: { fileName?: string; pasteId?: number },
	mime: string,
): string {
	const extension = EXTENSIONS[mime.toLowerCase()];
	const name = fileName?.trim() || (pasteId === undefined ? "image" : `image-${pasteId}`);
	if (!extension || /\.[a-z0-9]{2,5}$/i.test(name)) return name;
	return `${name}.${extension}`;
}

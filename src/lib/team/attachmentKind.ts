// Which attachments show inline (#1286 design v2, section 12): PNG, JPEG,
// GIF and WebP, by the media type the host stored and a check of the bytes
// themselves; text, Markdown and code as their first lines; HTML in a static
// opaque-origin sandboxed preview. SVG shows as text, never rendered;
// everything else is a file to download.
import { type TextPreview, textPreviewOfName } from "@/lib/files/textPreview";
import type { TeamAttachment } from "@/lib/team/teamModel";

/** Keyed by the host's word, so a Map: a plain object would answer for
 * `constructor` or `toString` too. */
const SIGNATURES: ReadonlyMap<string, (bytes: Uint8Array) => boolean> = new Map([
	["image/png", (bytes: Uint8Array) =>
		startsWith(bytes, [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])],
	["image/jpeg", (bytes: Uint8Array) => startsWith(bytes, [0xff, 0xd8, 0xff])],
	[
		"image/gif",
		(bytes: Uint8Array) =>
			startsWith(bytes, [0x47, 0x49, 0x46, 0x38]) &&
			(bytes[4] === 0x37 || bytes[4] === 0x39) &&
			bytes[5] === 0x61,
	],
	[
		"image/webp",
		(bytes: Uint8Array) =>
			startsWith(bytes, [0x52, 0x49, 0x46, 0x46]) &&
			startsWith(bytes.subarray(8), [0x57, 0x45, 0x42, 0x50]),
	],
]);

function startsWith(bytes: Uint8Array, prefix: readonly number[]): boolean {
	return prefix.every((byte, index) => bytes[index] === byte);
}

/** Whether the attachment is a kind of image that may show inline. */
export function showsInline(attachment: Pick<TeamAttachment, "mediaType">): boolean {
	return SIGNATURES.has(attachment.mediaType);
}

/** The image to show, when its bytes are what its stored type says; the
 * type shown is always the stored one, never one the reader claims. */
export function inlineImage(
	attachment: Pick<TeamAttachment, "mediaType">,
	dataB64: string,
): { mime: string; dataB64: string } | undefined {
	const matches = SIGNATURES.get(attachment.mediaType);
	if (!matches) return undefined;
	let head: Uint8Array;
	try {
		head = Uint8Array.from(atob(dataB64.slice(0, 16)), (char) =>
			char.charCodeAt(0),
		);
	} catch {
		return undefined;
	}
	return matches(head) ? { mime: attachment.mediaType, dataB64 } : undefined;
}

/** The host labels MP4 uploads as generic bytes. Only the selected preview
 * asks for a stream; the native reader checks the actual file type box. */
export function isMp4Candidate(file: TeamAttachment): boolean {
	return (file.mediaType === "video/mp4" || file.mediaType === "application/octet-stream")
		&& fileKindLabel(file.name) === "MP4";
}

/** A file's kind as its name says it, for its chip: the extension, as people
 * read it (`PDF`, `MD`); none for a name with no short one. */
export function fileKindLabel(name: string): string | undefined {
	const dot = name.lastIndexOf(".");
	if (dot <= 0) return undefined;
	const extension = name.slice(dot + 1);
	return /^[A-Za-z0-9]{1,5}$/.test(extension) ? extension.toUpperCase() : undefined;
}

/** How the file shows inline, when it is text. The host marks every file
 * whose bytes read as UTF-8 text `text/plain`, whatever its name; its name
 * then says Markdown, HTML, code or text. */
export function textPreviewOf(attachment: Pick<TeamAttachment, "mediaType" | "name" | "bytes">): TextPreview | undefined {
	if (attachment.mediaType !== "text/plain" || attachment.bytes === 0) return undefined;
	return textPreviewOfName(attachment.name);
}

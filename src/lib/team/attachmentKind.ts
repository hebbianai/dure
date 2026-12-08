// Which attachments show inline (#1286 design v2, section 12): PNG, JPEG,
// GIF and WebP, by the media type the host stored and a check of the bytes
// themselves. SVG, HTML and everything else are files to download.
import type { TeamAttachment } from "@/lib/team/teamModel";

const SIGNATURES: Readonly<Record<string, (bytes: Uint8Array) => boolean>> = {
	"image/png": (bytes) =>
		startsWith(bytes, [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
	"image/jpeg": (bytes) => startsWith(bytes, [0xff, 0xd8, 0xff]),
	"image/gif": (bytes) =>
		startsWith(bytes, [0x47, 0x49, 0x46, 0x38]) &&
		(bytes[4] === 0x37 || bytes[4] === 0x39) &&
		bytes[5] === 0x61,
	"image/webp": (bytes) =>
		startsWith(bytes, [0x52, 0x49, 0x46, 0x46]) &&
		startsWith(bytes.subarray(8), [0x57, 0x45, 0x42, 0x50]),
};

function startsWith(bytes: Uint8Array, prefix: readonly number[]): boolean {
	return prefix.every((byte, index) => bytes[index] === byte);
}

/** Whether the attachment is a kind of image that may show inline. */
export function showsInline(attachment: Pick<TeamAttachment, "mediaType">): boolean {
	return attachment.mediaType in SIGNATURES;
}

/** The image to show, when its bytes are what its stored type says; the
 * type shown is always the stored one, never one the reader claims. */
export function inlineImage(
	attachment: Pick<TeamAttachment, "mediaType">,
	dataB64: string,
): { mime: string; dataB64: string } | undefined {
	const matches = SIGNATURES[attachment.mediaType];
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

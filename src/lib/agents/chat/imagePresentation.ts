/**
 * How a person's message shows the images it holds, on every client: which
 * `[Image #N]` tokens leave its text and the box each thumbnail takes. This
 * module imports nothing, so the phone's build shares it.
 */

/** How one client sizes a message's thumbnails, in CSS pixels. Every
 * thumbnail of a row has `height` and the width its aspect makes it, clamped
 * to `minWidth`–`maxWidth`, covering its box and cropped only where that
 * clamp cuts it. `alone` is how a message's only image sits: `fit` keeps its
 * own aspect within the caps and is never enlarged; `row` sizes it like one
 * of a row. How a row that does not fit flows (wrapping, or scrolling
 * sideways) is the client's stylesheet's. */
export interface ThumbnailLayout {
	readonly height: number;
	readonly minWidth: number;
	readonly maxWidth: number;
	readonly alone: "fit" | "row";
}

/** Each client's thumbnails: one rule, one row of numbers per client. */
export const THUMBNAIL_LAYOUT = {
	/** 8rem tall, 4rem to 16rem wide; the row wraps. */
	desktop: { height: 128, minWidth: 64, maxWidth: 256, alone: "fit" },
	/** 6rem tall and the same widths, an only image too; the row scrolls
	 * sideways, so a message's pictures never take more than one line. */
	phone: { height: 96, minWidth: 64, maxWidth: 256, alone: "row" },
} as const satisfies Record<string, ThumbnailLayout>;

/** The box a thumbnail of a message holding `count` images takes from
 * before its bytes arrive, so nothing moves when they do. One of unknown
 * size takes the widest box, so learning its size can only shrink it. */
export function thumbnailBox(
	layout: ThumbnailLayout,
	count: number,
	size?: { width: number; height: number },
): { width: number; height: number } {
	if (!size) return { width: layout.maxWidth, height: layout.height };
	if (count > 1 || layout.alone === "row") {
		const width = (layout.height * size.width) / size.height;
		return {
			width: Math.round(
				Math.min(layout.maxWidth, Math.max(layout.minWidth, width)),
			),
			height: layout.height,
		};
	}
	const scale = Math.min(
		1,
		layout.height / size.height,
		layout.maxWidth / size.width,
	);
	return {
		width: Math.round(size.width * scale),
		height: Math.round(size.height * scale),
	};
}

/** The image types a message shows as thumbnails, by file extension: the
 * ones the computer reads back for an attached file and every client draws.
 * Any other attached file shows by its name. */
const SHOWN_IMAGE_EXTENSIONS: ReadonlySet<string> = new Set([
	"png",
	"jpg",
	"jpeg",
	"gif",
	"webp",
]);

/** Whether a file attached to a message shows as a thumbnail, by its name. */
export function isShownImageFile(fileName: string): boolean {
	const dot = fileName.lastIndexOf(".");
	return (
		dot > 0 && SHOWN_IMAGE_EXTENSIONS.has(fileName.slice(dot + 1).toLowerCase())
	);
}

/** Splits a line at its `[Image #N]` tokens, keeping each token's number. */
const IMAGE_TOKEN = /\[Image #(\d+)\]/;

/** The numbers of the `[Image #N]` tokens `text` holds. */
export function imageTokenNumbers(text: string): Set<number> {
	return new Set(
		text
			.split(IMAGE_TOKEN)
			.filter((_, place) => place % 2 === 1)
			.map(Number),
	);
}

/** `text` without the `[Image #N]` tokens whose number is `shown`. Where a
 * token sat between words they stay one space apart; a line left with
 * nothing on it goes, and so do blank lines left at either end. Every other
 * character stays as the person wrote it. */
export function withoutImageTokens(
	text: string,
	shown: ReadonlySet<number>,
): string {
	if (shown.size === 0) return text;
	let removed = false;
	const lines = text.split("\n").flatMap((line) => {
		// Even places hold text, odd ones a token's number.
		const parts = line.split(IMAGE_TOKEN);
		// The text between the tokens that leave.
		const pieces: string[] = [];
		let current = parts[0] ?? "";
		for (let place = 1; place < parts.length; place += 2) {
			const number = parts[place] ?? "";
			const after = parts[place + 1] ?? "";
			if (shown.has(Number(number))) {
				pieces.push(current);
				current = after;
			} else {
				current += `[Image #${number}]${after}`;
			}
		}
		if (pieces.length === 0) return [line];
		pieces.push(current);
		removed = true;
		const kept = pieces
			.map((piece, place) =>
				place === 0
					? piece.trimEnd()
					: place === pieces.length - 1
						? piece.trimStart()
						: piece.trim(),
			)
			.filter((piece) => piece.length > 0);
		return kept.length > 0 ? [kept.join(" ")] : [];
	});
	if (!removed) return text;
	while (lines.length > 0 && lines[0]?.trim() === "") lines.shift();
	while (lines.length > 0 && lines[lines.length - 1]?.trim() === "")
		lines.pop();
	return lines.join("\n");
}

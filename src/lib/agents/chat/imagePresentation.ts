/**
 * How a person's message shows the images it holds, on every client: which
 * `[Image #N]` tokens leave its text and the box each thumbnail takes. This
 * module imports nothing, so the phone's build shares it.
 */

/** A thumbnail's caps, in CSS pixels: 8rem tall, 4rem to 16rem wide. */
const THUMBNAIL = { height: 128, minWidth: 64, maxWidth: 256 } as const;

/** How a message's thumbnails sit: its only image alone, several in a row. */
export type ThumbnailLayout = "single" | "row";

/** The layout of a message that holds `count` images. */
export function thumbnailLayout(count: number): ThumbnailLayout {
	return count > 1 ? "row" : "single";
}

/** The box, in CSS pixels, a thumbnail takes from before its bytes arrive,
 * so nothing moves when they do. In a row, every image has the same height
 * and the width its aspect makes it within the caps, covering the box and
 * cropped only where that clamp cuts it. Alone, an image keeps its own
 * aspect within the caps and is never enlarged. One of unknown size takes
 * the widest box, so learning its size can only shrink the row. */
export function thumbnailBox(
	layout: ThumbnailLayout,
	size?: { width: number; height: number },
): { width: number; height: number } {
	if (!size) return { width: THUMBNAIL.maxWidth, height: THUMBNAIL.height };
	if (layout === "row") {
		const width = (THUMBNAIL.height * size.width) / size.height;
		return {
			width: Math.round(
				Math.min(THUMBNAIL.maxWidth, Math.max(THUMBNAIL.minWidth, width)),
			),
			height: THUMBNAIL.height,
		};
	}
	const scale = Math.min(
		1,
		THUMBNAIL.height / size.height,
		THUMBNAIL.maxWidth / size.width,
	);
	return {
		width: Math.round(size.width * scale),
		height: Math.round(size.height * scale),
	};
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

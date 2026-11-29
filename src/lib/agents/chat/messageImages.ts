import { splitPromptAttachments } from "@/lib/agents/attachmentPrompt";
import { t } from "@/lib/i18n";
import type { ProviderTranscriptAttachmentV1 } from "../../../../cli/lib/agent-transcript.mjs";
import type { MessageImageV1 } from "./agentConversationTypes";

/** One image a person's message shows, in the order it shows them. */
export interface PresentedMessageImage extends MessageImageV1 {
	/** Unique within the message, and names the source exactly: another
	 * source is another key. */
	key: string;
	/** The file the composer attached, by name. */
	fileName?: string;
}

/** The images a provider transcript entry references, as a message body
 * names them: each read back from the conversation's transcript. */
export function transcriptMessageImages(
	{ provider, conversationId }: { provider: string; conversationId: string },
	attachments: readonly ProviderTranscriptAttachmentV1[] = [],
): MessageImageV1[] {
	return attachments.map(({ record, index, pasteId, width, height }) => ({
		source: {
			kind: "provider_transcript",
			provider,
			conversationId,
			record,
			index,
		},
		...(width && height ? { size: { width, height } } : {}),
		...(pasteId === undefined ? {} : { pasteId }),
	}));
}

/** A person's message as its bubble shows it. The images are the ones the
 * message holds (`images`), then the files the composer attached by
 * reference, whose reference lines leave the text (`splitPromptAttachments`).
 * An `[Image #N]` token that stands for a shown image leaves the text too, so
 * the thumbnail takes its place; a token with no image stays as written. */
export function presentUserMessage(
	markdown: string,
	images: readonly MessageImageV1[] = [],
): { text: string; images: PresentedMessageImage[] } {
	const { body, attachments } = splitPromptAttachments(markdown);
	const shown = new Set(
		images.flatMap(({ pasteId }) => (pasteId === undefined ? [] : [pasteId])),
	);
	const files = attachments.map(({ path, fileName }) => ({
		source: { kind: "chat_attachment" as const, path },
		fileName,
	}));
	return {
		text: withoutImageTokens(body, shown),
		images: [...images, ...files].map((image, position) => ({
			...image,
			key: `${position}:${JSON.stringify(image.source)}`,
		})),
	};
}

/** A thumbnail's caps, in CSS pixels: 8rem tall, 4rem to 16rem wide. */
const THUMBNAIL = { height: 128, minWidth: 64, maxWidth: 256 } as const;

/** How a message's thumbnails sit: its only image alone, several in a row. */
export type ThumbnailLayout = "single" | "row";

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

/** A prompt in one summary line, as an agent row's "Asked:" shows it: the
 * person's words without the images they attached (the composer's file
 * references and Claude Code's `[Image #N]` tokens). A summary has no image
 * record to check a token against, and Claude Code writes one only for an
 * image it attached, so every token leaves. A prompt that was only images
 * says how many. Read where a prompt arrives, before its lines are joined. */
export function promptSummary(prompt: string): string {
	const { body, attachments } = splitPromptAttachments(prompt);
	const pasted = new Set(
		body
			.split(IMAGE_TOKEN)
			.filter((_, place) => place % 2 === 1)
			.map(Number),
	);
	const text = withoutImageTokens(body, pasted).trim();
	const images = pasted.size + attachments.length;
	if (text || images === 0) return text;
	return images === 1
		? t("agents.chat.image.label")
		: t("agents.chat.image.count", { count: images });
}

/** Splits a line at its `[Image #N]` tokens, keeping each token's number. */
const IMAGE_TOKEN = /\[Image #(\d+)\]/;

/** `text` without the `[Image #N]` tokens whose number is `shown`. Where a
 * token sat between words they stay one space apart; a line left with
 * nothing on it goes, and so do blank lines left at either end. Every other
 * character stays as the person wrote it. */
function withoutImageTokens(text: string, shown: ReadonlySet<number>) {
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

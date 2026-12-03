import { splitPromptAttachments } from "@/lib/agents/attachmentPrompt";
import { claudeCutPastedText } from "@/lib/agents/claudePastedText";
import { t } from "@/lib/i18n";
import type { ProviderTranscriptAttachmentV1 } from "../../../../cli/lib/agent-transcript.mjs";
import type { MessageImageV1 } from "./agentConversationTypes";
import {
	imageTokenNumbers,
	isShownImageFile,
	withoutImageTokens,
} from "./imagePresentation";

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

/** A file a person's message references by path, shown by its name. */
export interface PresentedMessageFile {
	readonly fileName: string;
	readonly path: string;
}

/** A person's message as its bubble shows it. The images are the ones the
 * message holds (`images`), then the image files the composer attached by
 * reference; every other attached file shows by name (`files`). The
 * reference lines leave the text (`splitPromptAttachments`). An `[Image #N]`
 * token that stands for a shown image leaves the text too, so the thumbnail
 * takes its place; a token with no image stays as written. */
export function presentUserMessage(
	markdown: string,
	images: readonly MessageImageV1[] = [],
): {
	text: string;
	images: PresentedMessageImage[];
	files: PresentedMessageFile[];
} {
	const { body, attachments } = splitPromptAttachments(markdown);
	const shown = new Set(
		images.flatMap(({ pasteId }) => (pasteId === undefined ? [] : [pasteId])),
	);
	const attachedImages = attachments
		.filter(({ fileName }) => isShownImageFile(fileName))
		.map(({ path, fileName }) => ({
			source: { kind: "chat_attachment" as const, path },
			fileName,
		}));
	return {
		text: withoutImageTokens(body, shown),
		images: [...images, ...attachedImages].map((image, position) => ({
			...image,
			key: `${position}:${JSON.stringify(image.source)}`,
		})),
		files: attachments
			.filter(({ fileName }) => !isShownImageFile(fileName))
			.map(({ path, fileName }) => ({ fileName, path })),
	};
}

/** A prompt in one summary line, as an agent row's "Asked:" shows it: the
 * person's words without the images they attached (the composer's file
 * references and Claude Code's `[Image #N]` tokens). A summary has no image
 * record to check a token against, and Claude Code writes one only for an
 * image it attached, so every token leaves. A prompt that was only images
 * says how many; one of only other files names them. A prompt Claude Code
 * recorded as a paste reads as it was sent, even one cut short before its
 * closing tag (`claudeCutPastedText`). Read where a prompt arrives, before
 * its lines are joined. */
export function promptSummary(prompt: string): string {
	const { body, attachments } = splitPromptAttachments(
		claudeCutPastedText(prompt),
	);
	const pasted = imageTokenNumbers(body);
	const text = withoutImageTokens(body, pasted).trim();
	if (text) return text;
	const images =
		pasted.size +
		attachments.filter(({ fileName }) => isShownImageFile(fileName)).length;
	if (images === 0)
		return attachments.map(({ fileName }) => fileName).join(", ");
	return images === 1
		? t("agents.chat.image.label")
		: t("agents.chat.image.count", { count: images });
}

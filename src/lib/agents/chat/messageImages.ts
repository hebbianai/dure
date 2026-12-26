import {
	isShownImageFile,
	openWorkMessage,
	splitPromptAttachments,
} from "@/lib/agents/attachmentPrompt";
import type { ProviderTranscriptAttachmentV1 } from "../../../../cli/lib/agent-transcript.mjs";
import type {
	PromptAttachmentReference,
	WorkMessageReplyQuote,
} from "../../../../cli/lib/contracts/prompt-attachments.mjs";
import type { MessageImageV1 } from "./agentConversationTypes";
import { withoutImageTokens } from "./imagePresentation";

/** One image a person's message shows, in the order it shows them. */
export interface PresentedMessageImage extends MessageImageV1 {
	/** Unique within the message, and names the source exactly: another
	 * source is another key. */
	key: string;
	/** The file the composer attached, by name. */
	fileName?: string;
	/** Its file on this computer: an attachment the composer saved here. */
	path?: string;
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

/** Only files the composer saved get automatic thumbnails: one received with
 * a Work message lies outside the folder they are read from. Resolving a
 * Windows share or device path from a transcript could contact a server or
 * open a device. A verbatim drive path from the composer is still a local
 * file. */
function canPreviewAttachment({
	path,
	fileName,
	received,
}: PromptAttachmentReference): boolean {
	if (received) return false;
	if (/^[\\/]{2}/.test(path) && !/^\\\\\?\\[A-Za-z]:\\/.test(path)) return false;
	return isShownImageFile(fileName);
}

/** A person's message as its bubble shows it. The images are the ones the
 * message holds (`images`), then the image files the composer attached by
 * reference; every other attached file shows by name (`files`). Files the
 * composer uploaded to a Host (`filesHost`, its name) stay there, where the
 * app cannot read them back: their images are counted (`imagesOnHost`), not
 * shown. The reference lines leave the text (`splitPromptAttachments`), as do
 * the instructions Dure writes around a message sent in Work. An
 * `[Image #N]` token that stands for a shown image leaves the text too, so
 * the thumbnail takes its place; a token with no image stays as written. */
export function presentUserMessage(
	markdown: string,
	images: readonly MessageImageV1[] = [],
	filesHost?: string,
): {
	text: string;
	images: PresentedMessageImage[];
	files: PresentedMessageFile[];
	imagesOnHost?: { host: string; count: number };
	replyTo?: WorkMessageReplyQuote;
} {
	const { body, attachments } = splitPromptAttachments(markdown);
	const replyTo = openWorkMessage(markdown)?.replyTo;
	const shown = new Set(
		images.flatMap(({ pasteId }) => (pasteId === undefined ? [] : [pasteId])),
	);
	const attachedImages = attachments
		.filter(canPreviewAttachment)
		.map(({ path, fileName }) => ({
			source: { kind: "chat_attachment" as const, path },
			fileName,
		}));
	const imagesOnHost =
		filesHost !== undefined && attachedImages.length > 0
			? { host: filesHost, count: attachedImages.length }
			: undefined;
	return {
		text: withoutImageTokens(body, shown),
		images: [...images, ...(imagesOnHost ? [] : attachedImages)].map(
			(image, position) => ({
				...image,
				key: `${position}:${JSON.stringify(image.source)}`,
				...(image.source.kind === "chat_attachment" ? { path: image.source.path } : {}),
			}),
		),
		files: attachments
			.filter((file) => !canPreviewAttachment(file))
			.map(({ path, fileName }) => ({ fileName, path })),
		...(imagesOnHost ? { imagesOnHost } : {}),
		...(replyTo ? { replyTo } : {}),
	};
}

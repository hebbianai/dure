/**
 * A person's message's pictures in its bubble (#1749): the ones this phone
 * sent and still holds first, drawn from memory, then the ones the computer
 * shows when asked (the files it names as pictures, then the inline images),
 * in one row.
 */

import type { ChatImages } from "./chatImagesView";
import { localPictures, pictureStrip } from "./composerPictures";
import type { ConversationImage } from "./conversationEntryWire";
import type { HeldFiles } from "./sentPictures";

export function messagePictures(
	images: ChatImages,
	conversationId: string | undefined,
	inline: readonly ConversationImage[],
	files: HeldFiles,
): HTMLElement | undefined {
	const asked = [...files.asked, ...inline];
	if (asked.length === 0) return pictureStrip(files.pictures, files.labels);
	return images.render(conversationId, asked, localPictures(files.pictures, files.labels));
}

/**
 * What a message's pictures are drawn from, for its row's key. Images are
 * named by their place in one conversation's transcript, so the
 * conversation counts only where the computer shows one.
 */
export function picturesKey(
	conversationId: string | undefined,
	inline: readonly ConversationImage[],
	files: HeldFiles,
): unknown[] {
	const asked = files.asked.length + inline.length > 0;
	return [
		inline,
		files.asked,
		asked ? conversationId : undefined,
		files.pictures.map((picture) => picture.id),
		files.others.map((file) => [file.name, file.label]),
	];
}

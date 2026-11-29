import {
	type InlineImage,
	readChatAttachment,
	readProviderTranscriptImages,
} from "@/lib/ipc";
import type { MessageImageSourceV1 } from "./agentConversationTypes";

/** The images of one person's message, each in its place or null. */
type RecordImages = ReadonlyArray<InlineImage | null>;

/** The most records whose images stay read for rows shown again (a row
 * the timeline remounts as it scrolls), and the most bytes they keep. */
const KEPT_RECORDS = 8;
const KEPT_BYTES = 64 * 1024 * 1024;
/** The most record reads in flight at once. */
const CONCURRENT_READS = 2;

interface KeptRecord {
	images: Promise<RecordImages>;
	bytes: number;
}

/** Read and reading records, least recently asked for first. */
const kept = new Map<string, KeptRecord>();
let reading = 0;
const queued: Array<() => void> = [];

/** `read` once one of the few read slots is free; a finished read hands its
 * slot straight to the next one waiting. */
async function inSlot<T>(read: () => Promise<T>): Promise<T> {
	if (reading < CONCURRENT_READS) reading += 1;
	else await new Promise<void>((start) => queued.push(start));
	try {
		return await read();
	} finally {
		const next = queued.shift();
		if (next) next();
		else reading -= 1;
	}
}

/** Drop the least recently asked records past the bounds; one in flight
 * still answers those that asked for it. */
function keepWithinBounds() {
	let bytes = 0;
	for (const record of kept.values()) bytes += record.bytes;
	for (const [key, record] of kept) {
		if (kept.size <= KEPT_RECORDS && bytes <= KEPT_BYTES) return;
		kept.delete(key);
		bytes -= record.bytes;
	}
}

/** The images of the message a transcript record holds: one read for every
 * thumbnail of the message, kept for rows shown again. A failed read is not
 * kept, so a row shown again may try once more. */
function recordImages({
	provider,
	conversationId,
	record,
}: Extract<MessageImageSourceV1, { kind: "provider_transcript" }>) {
	const key = JSON.stringify([provider, conversationId, record]);
	const known = kept.get(key);
	if (known) {
		kept.delete(key);
		kept.set(key, known);
		return known.images;
	}
	const entry: KeptRecord = {
		images: inSlot(() =>
			readProviderTranscriptImages(provider, conversationId, record),
		),
		bytes: 0,
	};
	kept.set(key, entry);
	entry.images.then(
		(images) => {
			entry.bytes = images.reduce(
				(total, image) => total + (image?.dataB64.length ?? 0),
				0,
			);
			keepWithinBounds();
		},
		() => {
			if (kept.get(key) === entry) kept.delete(key);
		},
	);
	keepWithinBounds();
	return entry.images;
}

/** How the bytes of each kind of source are read: through its owner's
 * bounded read, which refuses anything but an image of that message. */
const READ_IMAGE: {
	[Kind in MessageImageSourceV1["kind"]]: (
		source: Extract<MessageImageSourceV1, { kind: Kind }>,
	) => Promise<InlineImage>;
} = {
	provider_transcript: async (source) => {
		const image = (await recordImages(source))[source.index];
		if (!image) throw new Error("message_image_unavailable");
		return image;
	},
	chat_attachment: ({ path }) => readChatAttachment(path),
};

/** The bytes of an image attached to a person's message. */
export function readMessageImage(
	source: MessageImageSourceV1,
): Promise<InlineImage> {
	const read = READ_IMAGE[source.kind] as (
		source: MessageImageSourceV1,
	) => Promise<InlineImage>;
	return read(source);
}

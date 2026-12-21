import { decodeTextHead, type ShownText, TEXT_PREVIEW_BYTES } from "@/lib/files/textPreview";
import type { ConversationKey, TeamAttachment, TeamChannelsActions } from "@/lib/team/teamModel";

/** A text file's first bytes as text, read once for its card and the
 * viewer; none when they are not UTF-8 text. */
export interface TextHead {
	promise: Promise<ShownText | undefined>;
	/** Its text once read, so a card drawn again shows it at once. */
	done?: ShownText;
}

/** The heads a source has read, by conversation, message and file; a read
 * that failed is tried again the next time. */
const heads = new WeakMap<TeamChannelsActions, Map<string, TextHead>>();
const HEADS_HELD = 200;

export function textHead(
	actions: TeamChannelsActions,
	conversation: ConversationKey,
	seq: number,
	attachment: TeamAttachment,
): TextHead {
	let held = heads.get(actions);
	if (!held) {
		held = new Map();
		heads.set(actions, held);
	}
	const key = `${conversation}\u0000${seq}\u0000${attachment.id}`;
	const known = held.get(key);
	if (known) return known;
	const head: TextHead = {
		promise: actions
			.readAttachmentHead(conversation, attachment, seq, TEXT_PREVIEW_BYTES)
			.then(({ bytes, whole }) => {
				const text = decodeTextHead(bytes);
				return text === undefined ? undefined : { text, whole };
			}),
	};
	held.set(key, head);
	if (held.size > HEADS_HELD) held.delete(held.keys().next().value as string);
	head.promise.then(
		(text) => {
			head.done = text;
		},
		() => held.delete(key),
	);
	return head;
}


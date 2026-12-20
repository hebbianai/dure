/**
 * The files of a conversation with an agent (#2824): which of them show as
 * pictures, what the chip of every other says, and how one opens.
 *
 * Pictures are the chats' own thumbnails (`chatImagesView.ts`), read as they
 * come near the view and kept while the app runs. Any other file is read when
 * its chip is tapped, checked against what its message says of it
 * (`readWhole`), and handed to the phone's own viewer.
 */

import { isShownImageFile } from "@/lib/agents/chat/imagePresentation";
import { bytesToBase64 } from "@/lib/platform/base64";
import { fileKindLabel, inlineImage, showsInline } from "@/lib/team/attachmentKind";
import type { TeamRefused } from "@/lib/team/client/contract";
import { readPart, readWhole } from "@/lib/team/client/workspaceFiles";
import type { TeamAttachment, TeamMessage } from "@/lib/team/teamModel";
import { formatBytes } from "@/lib/usage/systemResources";
import { type AskImage, MAX_CHAT_IMAGE_BYTES } from "./chatImages";
import type { ConversationImage } from "./conversationEntryWire";
import { openingChip, type OpeningState } from "./fileChip";
import { t } from "./i18n";
import { type PersonalOutcome, type PersonalQuery, readPersonal, type ReceivedFile } from "./personalCommands";

/** The bytes one question asks for (`MAX_FILE_PART_BYTES`): each question is
 * a connection of its own. */
const PART_BYTES = 2 * 1024 * 1024;

/** Where a file is: the message that carries it. */
interface Carried {
	readonly conversation: string;
	readonly seq: number;
}

export interface TalkFilesOptions {
	readonly conversation: string;
	/** What the person calls the computer that keeps them. */
	readonly computer: string;
	readonly query: (query: PersonalQuery) => Promise<PersonalOutcome>;
	/** Shows a file in the phone's own viewer. Rejects with `no_app` where
	 * nothing on the phone opens its kind. */
	readonly show: (file: ReceivedFile) => Promise<void>;
	/** A chip says something else now, and may be taller for it. */
	readonly changed: () => void;
}

/** What became of a tap: how much of the file is there, or why it did not
 * open, as a locale key. */
type Tap = { readonly percent: number } | { readonly failed: string };

/** Why a file did not open, in words, as a locale key. */
const FAILED_TEXT: ReadonlyMap<string | undefined, string> = new Map([
	[undefined, "talk.unreachable"],
	["computer.unavailable", "talk.unreachable"],
	["computer.invalid_request", "talk.file.update"],
	["not_found", "talk.file.gone"],
	["unknown_attachment", "talk.file.gone"],
	["no_app", "talk.file.noApp"],
]);

/** Whether a message shows the file as a picture: of a kind the phone draws,
 * and no larger than a chat's. */
const isPicture = (file: TeamAttachment) => showsInline(file) && file.bytes <= MAX_CHAT_IMAGE_BYTES;

export function createTalkFiles(options: TalkFilesOptions) {
	const taps = new Map<string, Tap>();
	/** How the chip on screen of a file is told what became of its tap. */
	const chips = new Map<string, (state: OpeningState) => void>();
	const pictures = new Map<string, TeamAttachment>();
	let disposed = false;

	const placeOf = (seq: number, index: number) => `${seq}/${index}`;

	async function read(
		at: Carried,
		file: TeamAttachment,
		onProgress?: (bytes: number) => void,
	): Promise<Uint8Array | TeamRefused> {
		return readWhole(
			file,
			async (offset) => {
				const asked = { read: "file", ...at, attachment: file.id, offset, limit: PART_BYTES } as const;
				return readPersonal(await options.query(asked), (document) => readPart(document, file));
			},
			{ onProgress },
		);
	}

	function stateOf(file: TeamAttachment): OpeningState {
		const tap = taps.get(file.id);
		if (tap && "failed" in tap) return { detail: t(tap.failed, { computer: options.computer }), busy: false };
		if (tap) {
			const { percent } = tap;
			return { detail: percent > 0 ? t("talk.file.openingPart", { percent }) : t("talk.file.opening"), busy: true };
		}
		const kind = fileKindLabel(file.name);
		const size = formatBytes(file.bytes);
		return { detail: kind ? `${kind} · ${size}` : size, busy: false };
	}

	function tell(file: TeamAttachment, tap: Tap | undefined): void {
		if (disposed) return;
		if (tap) taps.set(file.id, tap);
		else taps.delete(file.id);
		chips.get(file.id)?.(stateOf(file));
		options.changed();
	}

	async function open(at: Carried, file: TeamAttachment): Promise<void> {
		const failed = (reason: string | undefined) =>
			tell(file, { failed: FAILED_TEXT.get(reason) ?? "talk.file.notOpened" });
		tell(file, { percent: 0 });
		let bytes: Uint8Array | TeamRefused;
		try {
			bytes = await read(at, file, (there) => {
				if (there < file.bytes) tell(file, { percent: Math.floor((there / file.bytes) * 100) });
			});
		} catch {
			return failed(undefined);
		}
		// Whoever left the conversation no longer waits for it.
		if (disposed) return;
		if ("refused" in bytes) return failed(bytes.refused.reason);
		try {
			await options.show({ name: file.name, mediaType: file.mediaType, dataB64: bytesToBase64(bytes) });
			tell(file, undefined);
		} catch (error) {
			failed(error === "no_app" ? "no_app" : "not_shown");
		}
	}

	return {
		/** A message's pictures, as the chats' thumbnails name them. */
		pictures({ seq, attachments = [] }: TeamMessage): readonly ConversationImage[] {
			return attachments.flatMap((file, index) => {
				if (!isPicture(file)) return [];
				pictures.set(placeOf(seq, index), file);
				return [{ record: seq, index, media_type: file.mediaType, byte_size: file.bytes, label: file.name }];
			});
		},
		/** Its other files, each as the chip that opens it. */
		others({ seq, attachments = [] }: TeamMessage): readonly HTMLElement[] {
			const at = { conversation: options.conversation, seq };
			return attachments
				.filter((file) => !isPicture(file))
				.map((file) => {
					const picture = isShownImageFile(file.name);
					const { item, show } = openingChip(file.name, picture, stateOf(file), () => void open(at, file));
					chips.set(file.id, show);
					return item;
				});
		},
		/** The bytes of a picture, for its thumbnail. */
		ask: (async (conversation, { record: seq, index }) => {
			const file = pictures.get(placeOf(seq, index));
			if (!file) return { outcome: "unavailable" };
			const bytes = await read({ conversation, seq }, file);
			// Out of reach now: a thumbnail asks again later.
			if ("refused" in bytes)
				return { outcome: bytes.refused.reason === "computer.unavailable" ? "refused" : "unavailable" };
			const image = inlineImage(file, bytesToBase64(bytes));
			return image
				? { outcome: "image", media_type: image.mime, data_b64: image.dataB64 }
				: { outcome: "unavailable" };
		}) satisfies AskImage,
		dispose() {
			disposed = true;
		},
	};
}

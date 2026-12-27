/**
 * The files of a conversation with an agent (#2824): which of them show as
 * pictures, what the chip of every other says, and how one opens.
 *
 * Pictures are the chats' own thumbnails (`chatImagesView.ts`), read as they
 * come near the view and kept while the app runs. A text, Markdown or code
 * file shows its first lines under its chip once its first bytes prove it is
 * text (#3114): Markdown as the chat reads it, never as HTML, the rest as
 * monospace lines. HTML files stay a clean chip rather than dumping raw markup
 * in the timeline. Any file is read when its chip or Show more is tapped,
 * checked against what its message says of it (`readWhole`), and handed to
 * the phone's own viewer, which saves and shares it.
 */

import { isShownImageFile } from "@/lib/agents/attachmentPrompt";
import { decodeTextHead, firstLines, type ShownText, TEXT_PREVIEW_BYTES, type TextPreview } from "@/lib/files/textPreview";
import { bytesToBase64 } from "@/lib/platform/base64";
import { fileKindLabel, inlineImage, showsInline, textPreviewOf } from "@/lib/team/attachmentKind";
import type { TeamRefused } from "@/lib/team/client/contract";
import { readPart, readWhole } from "@/lib/team/client/workspaceFiles";
import type { TeamAttachment, TeamMessage } from "@/lib/team/teamModel";
import { formatBytes } from "@/lib/usage/systemResources";
import type { CopyText } from "./chatCodeBlock";
import { type AskImage, createImageCache, MAX_CHAT_IMAGE_BYTES } from "./chatImages";
import { markdownBlocks } from "./chatMessageRow";
import type { ComposerItem } from "./composerPictures";
import type { ConversationImage } from "./conversationEntryWire";
import { element } from "./dom";
import { openingChip, type OpeningState } from "./fileChip";
import { t } from "./i18n";
import { type PersonalOutcome, type PersonalQuery, readPersonal, type ReceivedFile } from "./personalCommands";
import { pictureType } from "./promptPictures";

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
	/** Copies a code block of a Markdown file's first lines. */
	readonly copyText: CopyText;
}

/** Why a file did not open, in words, as a locale key. */
const FAILED_TEXT: ReadonlyMap<string | undefined, string> = new Map([
	[undefined, "talk.unreachable"],
	["computer.unavailable", "talk.unreachable"],
	["computer.invalid_request", "talk.file.update"],
	["not_found", "talk.file.gone"],
	["unknown_attachment", "talk.file.gone"],
	["no_app", "talk.file.noApp"],
	["computer.remote_unsupported", "talk.file.server"],
]);

/** Why a message's file could not be read to go with a new one, as locale
 * keys. Nothing went out without it. */
const UNREAD_TEXT: ReadonlyMap<string | undefined, readonly string[]> = new Map([
	[undefined, ["talk.refused.unreachable"]],
	["not_found", ["talk.file.gone", "talk.refused.unsent"]],
	["unknown_attachment", ["talk.file.gone", "talk.refused.unsent"]],
]);

/** Whether a message shows the file as a picture: of a kind the phone draws,
 * and no larger than a chat's. */
const isPicture = (file: TeamAttachment) => showsInline(file) && file.bytes <= MAX_CHAT_IMAGE_BYTES;

const textOf = (reason: string | undefined) => FAILED_TEXT.get(reason) ?? "talk.file.notOpened";

/** Nobody waits for the rest of it. */
const STOPPED: TeamRefused = { refused: { reason: "stopped" } };
/** Reasons that may pass: a thumbnail asks again by itself. */
const PASSING: ReadonlySet<string> = new Set(["stopped", "computer.unavailable"]);

interface Reading {
	/** Whether someone still waits for it. Asked before each part. */
	readonly wanted: () => boolean;
	readonly onProgress?: (bytes: number) => void;
}

/** The pictures of conversations seen while the app runs. */
export const seenPictures = createImageCache();

export function createTalkFiles(options: TalkFilesOptions) {
	/** The file being opened and how much of it is there. One at a time: the
	 * one tapped last is the one the person waits for. */
	let opening: { readonly file: TeamAttachment; percent: number; given?: boolean } | undefined;
	/** Why a file did not open or show, by its id, as a locale key. */
	const failures = new Map<string, string>();
	/** How the chip on screen of a file is told what became of it. */
	const chips = new Map<string, (state: OpeningState) => void>();
	const pictures = new Map<string, { readonly at: Carried; readonly file: TeamAttachment }>();
	/** The first bytes of text files, as text, by id; none where they are
	 * not text or could not be read. */
	const heads = new Map<string, { readonly promise: Promise<ShownText | undefined>; done?: ShownText }>();
	let disposed = false;

	const read = (at: Carried, file: TeamAttachment, { wanted, onProgress }: Reading) =>
		readWhole(
			file,
			async (offset) => {
				if (!wanted()) return STOPPED;
				const asked = { read: "file", ...at, attachment: file.id, offset, limit: PART_BYTES } as const;
				return readPersonal(await options.query(asked), (document) => readPart(document, file));
			},
			{ onProgress },
		);

	function stateOf(file: TeamAttachment): OpeningState {
		if (opening?.file.id === file.id) {
			const { percent } = opening;
			return { detail: percent > 0 ? t("talk.file.openingPart", { percent }) : t("talk.file.opening"), busy: true };
		}
		const failed = failures.get(file.id);
		if (failed) return { detail: t(failed, { computer: options.computer }), busy: false };
		const kind = fileKindLabel(file.name);
		const size = formatBytes(file.bytes);
		return { detail: kind ? `${kind} · ${size}` : size, busy: false };
	}

	function tell(file: TeamAttachment): void {
		chips.get(file.id)?.(stateOf(file));
		options.changed();
	}

	/** Reads the file and gives it to the viewer. Why not, as a locale key. */
	async function shown(
		at: Carried,
		file: TeamAttachment,
		reading: Reading & { readonly onGiven: () => void },
	): Promise<string | undefined> {
		let bytes: Uint8Array | TeamRefused;
		try {
			bytes = await read(at, file, reading);
		} catch {
			return textOf(undefined);
		}
		if ("refused" in bytes) return textOf(bytes.refused.reason);
		if (!reading.wanted()) return undefined;
		reading.onGiven();
		try {
			await options.show({ name: file.name, mediaType: file.mediaType, dataB64: bytesToBase64(bytes) });
			return undefined;
		} catch (error) {
			return textOf(error === "no_app" ? "no_app" : "not_shown");
		}
	}

	async function open(at: Carried, file: TeamAttachment): Promise<void> {
		// The viewer is coming up with the file before this one.
		if (opening?.given) return;
		const earlier = opening?.file;
		const mine = { file, percent: 0, given: false };
		opening = mine;
		failures.delete(file.id);
		if (earlier) tell(earlier);
		tell(file);
		const wanted = () => opening === mine;
		const why = await shown(at, file, {
			wanted,
			onProgress: (there) => {
				if (!wanted() || there === file.bytes) return;
				mine.percent = Math.floor((there / file.bytes) * 100);
				tell(file);
			},
			onGiven: () => {
				mine.given = true;
			},
		});
		if (!wanted()) return;
		opening = undefined;
		if (why) failures.set(file.id, why);
		tell(file);
	}

	function chipOf(at: Carried, file: TeamAttachment): HTMLElement {
		const picture = isShownImageFile(file.name);
		const { chip, show } = openingChip(file.name, picture, stateOf(file), () => void open(at, file));
		chips.set(file.id, show);
		return chip;
	}

	/** A text file's first 64 KB, in one question. A read that may pass is
	 * asked again the next time the file is drawn. */
	function headOf(at: Carried, file: TeamAttachment) {
		const known = heads.get(file.id);
		if (known) return known;
		const asked = { read: "file", ...at, attachment: file.id, offset: 0, limit: TEXT_PREVIEW_BYTES } as const;
		const head: { readonly promise: Promise<ShownText | undefined>; done?: ShownText } = {
			promise: options.query(asked).then(
				(outcome) => {
					const part = readPersonal(outcome, (document) => readPart(document, file));
					if ("refused" in part) {
						if (PASSING.has(part.refused.reason)) heads.delete(file.id);
						return undefined;
					}
					const bytes = part.data.subarray(0, TEXT_PREVIEW_BYTES);
					const text = decodeTextHead(bytes);
					if (text === undefined) return undefined;
					head.done = { text, whole: !part.more && bytes.length === file.bytes };
					return head.done;
				},
				() => {
					heads.delete(file.id);
					return undefined;
				},
			),
		};
		heads.set(file.id, head);
		return head;
	}

	/** A text file's chip with its first lines under it, and Show more where
	 * there is more. Both open it as the chip does. */
	function textCard(
		at: Carried,
		file: TeamAttachment,
		kind: Exclude<TextPreview, "html">,
		text: ShownText,
	): HTMLElement {
		const card = element("div", "chat__text");
		const opens = chipOf(at, file);
		opens.classList.add("chat__text-chip");
		const { lines, more } = firstLines(text.text);
		const body = element("div", `chat__text-lines chat__text-lines--${kind}`);
		if (kind === "markdown") body.append(...markdownBlocks(lines, options.copyText));
		else body.append(element("pre", "chat__text-pre", lines));
		card.append(opens, body);
		const showMore = () => {
			if (card.querySelector(".chat__text-more")) return;
			body.classList.add("chat__text-lines--cut");
			const button = element("button", "chat__text-more", t("talk.file.showMore"));
			button.type = "button";
			button.addEventListener("click", () => void open(at, file));
			card.append(button);
		};
		if (more || !text.whole) showMore();
		// Lines longer than the phone is wide fill the card before ten do.
		else requestAnimationFrame(() => body.scrollHeight > body.clientHeight + 1 && showMore());
		return card;
	}

	/** A text file: its chip until its first bytes prove it is text, then its
	 * card. */
	function textFile(at: Carried, file: TeamAttachment, kind: Exclude<TextPreview, "html">): HTMLElement {
		const head = headOf(at, file);
		if (head.done) return textCard(at, file, kind, head.done);
		const holder = element("div", "chat__text-holder");
		holder.append(chipOf(at, file));
		void head.promise.then((text) => {
			if (disposed || !text) return;
			holder.replaceChildren(textCard(at, file, kind, text));
			options.changed();
		});
		return holder;
	}

	const carriedIn = (seq: number): Carried => ({ conversation: options.conversation, seq });

	return {
		/** A message's pictures, as the chats' thumbnails name them. */
		pictures({ seq, attachments = [] }: TeamMessage): readonly ConversationImage[] {
			return attachments.flatMap((file, index) => {
				if (!isPicture(file)) return [];
				pictures.set(file.id, { at: carriedIn(seq), file });
				const { id, name: label, mediaType: media_type, bytes: byte_size } = file;
				return [{ record: seq, index, media_type, byte_size, label, file: id }];
			});
		},
		/** Its other files, each as the chip that opens it, a text file with
		 * its first lines under it. */
		others({ seq, attachments = [] }: TeamMessage): readonly HTMLElement[] {
			return attachments
				.filter((file) => !isPicture(file))
				.map((file) => {
					const kind = textPreviewOf(file);
					return kind && kind !== "html" ? textFile(carriedIn(seq), file, kind) : chipOf(carriedIn(seq), file);
				});
		},
		/** The bytes of a picture, for its thumbnail. */
		ask: (async (_, image) => {
			const picture = pictures.get(image.file ?? "");
			if (!picture) return { outcome: "unavailable" };
			const { at, file } = picture;
			const bytes = await read(at, file, { wanted: () => !disposed });
			if ("refused" in bytes) {
				const { reason } = bytes.refused;
				if (PASSING.has(reason)) return { outcome: "refused" };
				failures.set(file.id, textOf(reason));
				return { outcome: "unavailable" };
			}
			const shows = inlineImage(file, bytesToBase64(bytes));
			return shows
				? { outcome: "image", media_type: shows.mime, data_b64: shows.dataB64 }
				: { outcome: "unavailable" };
		}) satisfies AskImage,
		/** A picture that can't be shown: the chip that says why, and opens it. */
		unshown(image: ConversationImage): HTMLElement | undefined {
			const picture = pictures.get(image.file ?? "");
			return picture && chipOf(picture.at, picture.file);
		},
		/** The message's files, read whole to go with a new one, a file being the
		 * one message's it went with. `clientId` names that message, and by it
		 * each file as the desktop names it (`sendPostFiles`). Or why one can't
		 * go, as locale keys. */
		async copies(
			{ seq, attachments = [] }: TeamMessage,
			clientId: string,
		): Promise<{ readonly items: readonly ComposerItem[] } | { readonly problem: readonly string[] }> {
			const items: ComposerItem[] = [];
			for (const [index, file] of attachments.entries()) {
				const bytes = await read(carriedIn(seq), file, { wanted: () => true }).catch(() => undefined);
				if (!bytes || "refused" in bytes)
					return { problem: UNREAD_TEXT.get(bytes?.refused.reason) ?? ["talk.refused.unsent"] };
				const named = { id: `${clientId}-f${index}`, name: file.name };
				const mediaType = isPicture(file) ? pictureType(bytes) : undefined;
				items.push(
					mediaType
						? { ...named, picture: { id: named.id, mediaType, dataB64: bytesToBase64(bytes) } }
						: { ...named, file: new Blob([bytes], { type: file.mediaType }) },
				);
			}
			return { items };
		},
		/** The conversation is left: nothing more is read, and nothing opens. */
		dispose() {
			disposed = true;
			opening = undefined;
			chips.clear();
		},
	};
}

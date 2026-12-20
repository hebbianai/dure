/**
 * The files the person sends with an answer (#2824), over the phone's own link.
 * The steps are the desktop's (`sendWhole`), in longer parts since each is a
 * connection of its own. What only this link needs is here: a step whose answer
 * was lost is sent again, and an upload whose long parts don't get through in
 * time begins again in short ones.
 */

import { base64ToBytes } from "@/lib/platform/base64";
import type { TeamRefused } from "@/lib/team/client/contract";
import { type OutgoingFile, sendWhole, type TakeStep, type TransferOptions } from "@/lib/team/client/workspaceFiles";
import type { TeamAttachment } from "@/lib/team/teamModel";
import type { ComposerItem } from "./composerPictures";
import { type PersonalCommand, type PersonalOutcome, readPersonal } from "./personalCommands";

type Ask = (command: PersonalCommand) => Promise<PersonalOutcome>;

/** What one part brings (Rust `MAX_UPLOAD_PART_BYTES`). */
const PART_BYTES = 1024 * 1024;
/** What a slow link brings before the phone, or the computer, gives up on it. */
const SLOW_PART_BYTES = 128 * 1024;

/** The phone did not get through at all. */
const UNREACHED: TeamRefused = { refused: { reason: "unreached" } };
const UNREADABLE: TeamRefused = { refused: { reason: "unreadable" } };

/** Whether the step was done isn't known. Done twice, it is there once. */
const UNSURE: ReadonlySet<string | undefined> = new Set(["unreached", "computer.unavailable"]);
/** The computer waited too long for it, or kept it and its word was lost. */
const FORGOTTEN = "computer.upload_unknown";

const reasonOf = (answer: unknown) => (answer as Partial<TeamRefused>).refused?.reason;

/** Why a file did not go, as a locale key. No message went out before it. */
const UNSENT_TEXT: ReadonlyMap<string, string> = new Map([
	["unreached", "talk.refused.unreachable"],
	["unreadable", "talk.refused.unreadable"],
	["computer.unavailable", "talk.refused.unsent"],
	[FORGOTTEN, "talk.refused.unsent"],
	["computer.invalid_request", "talk.refused.update"],
	["member.storage", "talk.refused.noRoom"],
	["disk_low", "talk.refused.noRoom"],
	...["path", "hidden_character", "control_character", "not_one_line", "too_long"].map(
		(why) => [`invalid_file.${why}`, "talk.refused.fileName"] as const,
	),
]);

/** Rejects once the person took it back, whatever is still on its way. */
function stopped(signal: AbortSignal | undefined): Promise<never> {
	const ends = new Promise<never>((_, reject) => {
		signal?.addEventListener("abort", () => reject(signal.reason), { once: true });
	});
	// It also ends what already went through.
	ends.catch(() => {});
	return ends;
}

/** Sends `file` for an answer in `conversation`. Its progress only goes on.
 * A link that turns out slow stays so in `pace`, for the files after it. */
async function sendFile(
	command: Ask,
	conversation: string,
	file: OutgoingFile,
	pace: { partBytes: number },
	{ signal, onProgress }: TransferOptions,
): Promise<TeamAttachment | TeamRefused> {
	let furthest = 0;
	let upload: string | undefined;
	let last = "begin" as "begin" | "part" | "end";
	const stop = stopped(signal);
	const take: TakeStep = async (step, read) => {
		if ("upload" in step) upload = step.upload;
		last = step.do;
		const asked = { ...step, do: `upload_${step.do}` } as PersonalCommand;
		const tried = async () => {
			try {
				return readPersonal(await command(asked), read);
			} catch {
				return UNREACHED;
			}
		};
		const answer = await Promise.race([tried(), stop]);
		return UNSURE.has(reasonOf(answer)) ? Promise.race([tried(), stop]) : answer;
	};
	const send = () =>
		sendWhole(conversation, file, take, {
			signal,
			partBytes: pace.partBytes,
			onProgress: (there) => {
				if (there <= furthest) return;
				furthest = there;
				onProgress?.(there);
			},
		});
	try {
		const sent = await send();
		const why = reasonOf(sent);
		const late = last === "part" && (why === FORGOTTEN || UNSURE.has(why));
		if (late) pace.partBytes = SLOW_PART_BYTES;
		return late || why === FORGOTTEN ? await send() : sent;
	} catch (error) {
		// What came of it goes now. Unsaid, it goes once it waited too long.
		if (upload !== undefined) void command({ do: "upload_cancel", upload }).catch(() => {});
		throw error;
	}
}

const bytesOf = async (item: ComposerItem): Promise<Uint8Array<ArrayBuffer>> =>
	"picture" in item ? base64ToBytes(item.picture.dataB64) : new Uint8Array(await item.file.arrayBuffer());

/** Near enough for how far it is: base64 writes three bytes as four letters. */
const sizeOf = (item: ComposerItem) =>
	"picture" in item ? (item.picture.dataB64.length * 3) / 4 : item.file.size;

/** The way for the files of the answers in `conversation`. */
export function createTalkUploads(command: Ask, conversation: string) {
	/** The files that are there for an answer to carry, by what they were sent
	 * as: an answer sent again does not send them again. */
	const there = new Map<string, string>();
	return {
		/**
		 * Sends them one after another, for the ids an answer carries them by, or
		 * why one did not go, as a locale key. `onProgress` hears the share of all
		 * of it that is there, from 0 to 1. Rejects once `signal` stops it.
		 */
		async send(
			items: readonly ComposerItem[],
			{ signal, onProgress }: { readonly signal: AbortSignal; readonly onProgress: (share: number) => void },
		): Promise<{ readonly attachments: readonly string[] } | { readonly problem: string }> {
			const all = items.reduce((sum, item) => sum + sizeOf(item), 0);
			const attachments: string[] = [];
			const pace = { partBytes: PART_BYTES };
			let before = 0;
			for (const item of items) {
				let id = there.get(item.id);
				if (id === undefined) {
					const { id: clientId, name } = item;
					const mediaType = "picture" in item ? item.picture.mediaType : item.file.type;
					const bytes = await bytesOf(item).catch(() => undefined);
					const sent = bytes
						? await sendFile(command, conversation, { name, mediaType, bytes, clientId }, pace, {
								signal,
								onProgress: (part) => onProgress((before + part) / all),
							})
						: UNREADABLE;
					if ("refused" in sent) {
						return { problem: UNSENT_TEXT.get(sent.refused.reason) ?? "talk.refused.other" };
					}
					id = sent.id;
					there.set(item.id, id);
				}
				before += sizeOf(item);
				onProgress(before / all);
				attachments.push(id);
			}
			return { attachments };
		},
		/** The computer let go of them: the next answer sends them again. */
		forget: () => there.clear(),
	};
}

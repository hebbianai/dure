/**
 * A file the person sends with an answer (#2824), over the phone's own link.
 * The steps are the desktop's (`sendWhole`), in longer parts since each is a
 * connection of its own. What only this link needs is here: a step whose answer
 * was lost is sent again, and an upload that waited too long begins again.
 */

import type { TeamRefused } from "@/lib/team/client/contract";
import { type OutgoingFile, sendWhole, type TakeStep, type TransferOptions } from "@/lib/team/client/workspaceFiles";
import type { TeamAttachment } from "@/lib/team/teamModel";
import { type PersonalCommand, type PersonalOutcome, readPersonal } from "./personalCommands";

/** What one part brings (Rust `MAX_UPLOAD_PART_BYTES`). */
const PART_BYTES = 1024 * 1024;
/** What a slow link brings within the minute the computer waits for a part. */
const SLOW_PART_BYTES = 128 * 1024;

const UNREACHED: TeamRefused = { refused: { reason: "computer.unavailable" } };

const refusedFor = (answer: unknown, reason: string) =>
	(answer as Partial<TeamRefused>).refused?.reason === reason;

/** Sends `file` for an answer in `conversation`. Its progress only goes on. */
export async function sendFile(
	command: (command: PersonalCommand) => Promise<PersonalOutcome>,
	conversation: string,
	file: OutgoingFile,
	{ signal, onProgress }: TransferOptions = {},
): Promise<TeamAttachment | TeamRefused> {
	let furthest = 0;
	const take: TakeStep = async (step, read) => {
		const asked = { ...step, do: `upload_${step.do}` } as PersonalCommand;
		const once = async () => {
			try {
				return readPersonal(await command(asked), read);
			} catch {
				return UNREACHED;
			}
		};
		const answer = await once();
		signal?.throwIfAborted();
		// Whether it was done isn't known. Done twice, it is there once.
		return refusedFor(answer, "computer.unavailable") ? once() : answer;
	};
	const send = (partBytes: number) =>
		sendWhole(conversation, file, take, {
			signal,
			partBytes,
			onProgress: (there) => {
				if (there <= furthest) return;
				furthest = there;
				onProgress?.(there);
			},
		});
	const sent = await send(PART_BYTES);
	return refusedFor(sent, "computer.upload_unknown") ? send(SLOW_PART_BYTES) : sent;
}

// Files in and out of the personal workspace of a backend, this computer's or
// a server's (#2825). Their bytes go over the requests the rest of it uses, in
// parts. No path crosses: a backend that opened one somebody names would read
// files for whoever can name them.
import { base64ToBytes, bytesToBase64 } from "@/lib/platform/base64";
import { sha256Hex } from "@/lib/platform/sha256";
import { readAttachment, type TeamRefused } from "@/lib/team/client/contract";
import { reached, UNREADABLE } from "@/lib/team/client/personalTeamClient";
import { type Document, record, text } from "@/lib/team/client/wireReaders";
import type { AttachmentStream, ConversationId, TeamAttachment } from "@/lib/team/teamModel";

/** The largest file a workspace keeps. */
export const MAX_FILE_BYTES = 32 * 1024 * 1024;
/** The bytes one request carries: in base64 they fit in a request of the
 * link. */
const PART_BYTES = 128 * 1024;

/** The core's own words for a file it would refuse once all of it came. */
const EMPTY: TeamRefused = { refused: { reason: "invalid_file.no_bytes" } };
const TOO_LARGE: TeamRefused = { refused: { reason: "invalid_file.too_large" } };

/** The backend's requests for files, as `PersonalCalls` are for the rest. */
export interface FileCalls {
	streamVideo?(conversation: ConversationId, file: TeamAttachment, seq: number): Promise<AttachmentStream>;
	/** A step of sending one: its beginning, a part, or its end. */
	upload(step: Record<string, unknown>): Promise<unknown>;
	/** A part of one that a message carries. */
	file(asked: Record<string, unknown>): Promise<unknown>;
}

/** A file the person sends. */
export interface OutgoingFile {
	name: string;
	/** What this app takes it for, until the message comes back with what the
	 * backend found. */
	mediaType: string;
	bytes: Uint8Array<ArrayBuffer>;
	/** Names it through every try: sent again under the same one, it is there
	 * once. */
	clientId: string;
}

export interface TransferOptions {
	/** Ends it between two parts; it rejects then. */
	signal?: AbortSignal;
	/** How many bytes are there. */
	onProgress?(bytes: number): void;
}

export type WorkspaceFiles = ReturnType<typeof createWorkspaceFiles>;

export function createWorkspaceFiles(calls: FileCalls) {
	return {
		...(calls.streamVideo && { streamVideo: calls.streamVideo }),
		/** Sends a file for `conversation`, for a post there to carry. */
		async send(
			conversation: ConversationId,
			file: OutgoingFile,
			options: TransferOptions = {},
		): Promise<TeamAttachment | TeamRefused> {
			return sendWhole(conversation, file, (step, read) => reached(() => calls.upload(step), read), options);
		},
		/** The bytes of a file a message carries, once they are the ones that
		 * message says. */
		async read(
			{ conversation, seq }: { conversation: ConversationId; seq: number },
			file: TeamAttachment,
			{ signal, onProgress }: TransferOptions = {},
		): Promise<Uint8Array<ArrayBuffer> | TeamRefused> {
			return readWhole(
				file,
				(offset) =>
					reached(
						() => calls.file({ conversation, seq, attachment: file.id, offset, limit: PART_BYTES }),
						(doc) => readPart(doc, file),
					),
				{ signal, onProgress },
			);
		},
		/** At most the first `limit` bytes of a file a message carries, in one
		 * request, for its preview: `whole` when they are all of it. Not
		 * checked against the file's hash, which only all of it can be. */
		async head(
			{ conversation, seq }: { conversation: ConversationId; seq: number },
			file: TeamAttachment,
			limit: number,
		): Promise<{ bytes: Uint8Array<ArrayBuffer>; whole: boolean } | TeamRefused> {
			const part = await reached(
				() => calls.file({ conversation, seq, attachment: file.id, offset: 0, limit }),
				(doc) => readPart(doc, file),
			);
			if ("refused" in part) return part;
			const bytes = part.data.length > limit ? part.data.slice(0, limit) : part.data;
			return { bytes, whole: !part.more && bytes.length === file.bytes };
		},
	};
}

/** A step of sending a file. */
type UploadStep =
	| {
			do: "begin";
			conversation: ConversationId;
			name: string;
			clientId: string;
			bytes: number;
			sha256: string;
	  }
	| { do: "part"; upload: string; offset: number; data: string }
	| { do: "end"; upload: string };

/** Asks for a step, and has its answer read. */
export type TakeStep = <T>(step: UploadStep, read: (doc: Document) => T | TeamRefused) => Promise<T | TeamRefused>;

/** Sends `file` for `conversation` step by step, `partBytes` at a time. */
export async function sendWhole(
	conversation: ConversationId,
	{ name, mediaType, bytes, clientId }: OutgoingFile,
	take: TakeStep,
	{ signal, onProgress, partBytes = PART_BYTES }: TransferOptions & { partBytes?: number } = {},
): Promise<TeamAttachment | TeamRefused> {
	if (bytes.length === 0) return EMPTY;
	if (bytes.length > MAX_FILE_BYTES) return TOO_LARGE;
	const sha256 = await sha256Hex(bytes);
	signal?.throwIfAborted();
	const begun = await take(
		{ do: "begin", conversation, name, clientId, bytes: bytes.length, sha256 },
		({ upload }) => (text(upload) ? { upload } : UNREADABLE),
	);
	if ("refused" in begun) return begun;
	const { upload } = begun;
	for (let offset = 0; offset < bytes.length; offset += partBytes) {
		signal?.throwIfAborted();
		const part = bytes.subarray(offset, offset + partBytes);
		const there = offset + part.length;
		const taken = await take({ do: "part", upload, offset, data: bytesToBase64(part) }, ({ received }) =>
			received === there ? { received } : UNREADABLE,
		);
		if ("refused" in taken) return taken;
		onProgress?.(there);
	}
	signal?.throwIfAborted();
	return take({ do: "end", upload }, (doc) => {
		const reply = record(doc.reply);
		return reply?.reply === "uploaded" && text(reply.attachment)
			? { id: reply.attachment, name, mediaType, bytes: bytes.length, sha256 }
			: UNREADABLE;
	});
}

/** A part of a file, from where it was asked for. */
interface FilePart {
	data: Uint8Array<ArrayBuffer>;
	more: boolean;
}

/** The bytes of `file`, once they are the ones its message says, from the
 * parts `ask` brings. Each but the last has at least `PART_BYTES`. */
export async function readWhole(
	file: TeamAttachment,
	ask: (offset: number) => Promise<FilePart | TeamRefused>,
	{ signal, onProgress }: TransferOptions = {},
): Promise<Uint8Array<ArrayBuffer> | TeamRefused> {
	if (file.bytes > MAX_FILE_BYTES) return UNREADABLE;
	const bytes = new Uint8Array(file.bytes);
	let offset = 0;
	let more = true;
	while (more) {
		signal?.throwIfAborted();
		const part = await ask(offset);
		if ("refused" in part) return part;
		const { data } = part;
		// Only the last part is short: a backend that gave less at a time
		// could go on for as long as it likes.
		if (offset + data.length > bytes.length || (part.more && data.length < PART_BYTES)) return UNREADABLE;
		bytes.set(data, offset);
		offset += data.length;
		more = part.more;
		onProgress?.(offset);
	}
	const isWhole = offset === bytes.length && (await sha256Hex(bytes)) === file.sha256;
	return isWhole ? bytes : UNREADABLE;
}

/** A host's answer as a part of `file`. */
export function readPart(doc: Record<string, unknown>, file: TeamAttachment): FilePart | TeamRefused {
	if (readAttachment(doc.file)?.id !== file.id || !text(doc.data)) return UNREADABLE;
	try {
		return { data: base64ToBytes(doc.data), more: doc.more === true };
	} catch {
		return UNREADABLE;
	}
}

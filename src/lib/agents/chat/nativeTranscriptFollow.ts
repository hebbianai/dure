import { joinedTranscriptToolCalls } from "@/lib/agents/chat/transcriptToolCalls";
import type {
	NewerTranscriptCursor,
	ProviderConversationActivity,
	ProviderTranscriptFollowMessage,
} from "@/lib/ipc/conversations";
import { AGENT_TRANSCRIPT_MAX_ENTRIES } from "../../../../cli/lib/agent-transcript.mjs";

/** A shown terminal Agent's transcript follows what the provider writes while
 * the Agent works: each change the desktop reports on the transcript's file
 * reads what was appended since the newest read, at most once per this many
 * milliseconds. A whole read still happens whenever the refresh cursor
 * moves (see `nativeAgentChatRefreshCursor`). */
const NATIVE_TRANSCRIPT_FOLLOW_INTERVAL_MS = 1_000;

/** The reader's bounds of one read (dure-provider-transcript), in its own
 * units: a join that would pass them, or the messages a view projects from
 * one read, is read whole instead, which the reader bounds again. */
const MAX_JOINED_TOOL_CALLS = 10_000;
const MAX_JOINED_TEXT_BYTES = 16 * 1024 * 1024;
const MAX_JOINED_TOOL_BYTES = 8 * 1024 * 1024;

function transcriptCursor(value: unknown): value is NewerTranscriptCursor {
	const cursor = value as Partial<NewerTranscriptCursor> | null | undefined;
	return (
		Number.isSafeInteger(cursor?.offset) &&
		(cursor?.offset as number) >= 0 &&
		typeof cursor?.file === "string" &&
		cursor.file.length > 0
	);
}

function sameCursor(
	left: NewerTranscriptCursor | undefined,
	right: NewerTranscriptCursor | undefined,
): boolean {
	return left?.offset === right?.offset && left?.file === right?.file;
}

/** Whether `read` holds records past where `than` ends, in the same file. */
export function readsFurther(
	read: ProviderConversationActivity,
	than: ProviderConversationActivity,
): boolean {
	return (
		transcriptCursor(read.newerCursor) &&
		transcriptCursor(than.newerCursor) &&
		read.newerCursor.file === than.newerCursor.file &&
		read.newerCursor.offset > than.newerCursor.offset
	);
}

function holdsAny(values: unknown): boolean {
	return Array.isArray(values) && values.length > 0;
}

/** The newest final answer once `newer` is read after `base`: a user message
 * clears it, as it does within one read. */
function joinedFinalResponse(
	base: ProviderConversationActivity,
	newer: ProviderConversationActivity,
): string | null | undefined {
	if (typeof newer.finalResponse === "string") return newer.finalResponse;
	return newer.entries.some((entry) => entry.role === "user")
		? null
		: base.finalResponse;
}

/** The joined read's size, when it stays within one read's bounds. */
function joinedSize(
	base: ProviderConversationActivity,
	newer: ProviderConversationActivity,
	entries: number,
	toolCalls: number,
): ProviderConversationActivity["size"] {
	if (!base.size || !newer.size) return undefined;
	const size = {
		textBytes: base.size.textBytes + newer.size.textBytes,
		toolBytes: base.size.toolBytes + newer.size.toolBytes,
	};
	return entries <= AGENT_TRANSCRIPT_MAX_ENTRIES &&
		toolCalls <= MAX_JOINED_TOOL_CALLS &&
		size.textBytes <= MAX_JOINED_TEXT_BYTES &&
		size.toolBytes <= MAX_JOINED_TOOL_BYTES
		? size
		: undefined;
}

/** `newer`, read after `base`'s newer cursor, joined onto `base` as one read
 * (see `joinedTranscriptToolCalls`). `base` itself when nothing was
 * appended; undefined when only a whole read continues: `newer` does not
 * reach back to where `base` ended (it names an older cursor), names no
 * newer cursor or another file's, or the joined read would pass the bounds
 * of one read (counted in the reader's units, from each read's `size`). */
export function appendNewerTranscriptRead(
	base: ProviderConversationActivity,
	newer: ProviderConversationActivity,
): ProviderConversationActivity | undefined {
	if (
		newer.olderCursor !== undefined ||
		!transcriptCursor(newer.newerCursor) ||
		newer.newerCursor.file !== base.newerCursor?.file
	) {
		return undefined;
	}
	if (
		newer.entries.length === 0 &&
		!holdsAny(newer.tools) &&
		!holdsAny(newer.results) &&
		sameCursor(newer.newerCursor, base.newerCursor)
	) {
		return base;
	}
	const entries = [...base.entries, ...newer.entries];
	const tools = joinedTranscriptToolCalls([
		{ entryCount: base.entries.length, tools: base.tools },
		{
			entryCount: newer.entries.length,
			tools: newer.tools,
			results: newer.results,
		},
	]);
	const size = joinedSize(base, newer, entries.length, tools.length);
	if (!size) return undefined;
	return {
		...base,
		entries,
		finalResponse: joinedFinalResponse(base, newer),
		tools,
		newerCursor: newer.newerCursor,
		size,
	};
}

/** The next read of a followed transcript: what was appended since `base`,
 * joined onto it, when `base` names where that starts; otherwise, or when
 * that read fails or cannot join (the file was replaced or rewritten, or
 * grew past one read), the whole newest read. `read(after)` reads after a
 * newer cursor, `read()` the newest read. */
export async function readFollowedTranscript(
	base: ProviderConversationActivity,
	read: (
		after?: NewerTranscriptCursor,
	) => Promise<ProviderConversationActivity>,
): Promise<ProviderConversationActivity> {
	if (transcriptCursor(base.newerCursor)) {
		const newer = await read(base.newerCursor).catch(() => undefined);
		const joined = newer && appendNewerTranscriptRead(base, newer);
		if (joined) return joined;
	}
	return read();
}

/** Tries to start a follow of a transcript its provider has not written yet
 * (a new conversation, as work starts) before giving up: waits of 1, 2, 4,
 * 8 and 8 s. Any other refusal is final. */
const FOLLOW_RETRY_WAITS_MS = [1_000, 2_000, 4_000, 8_000, 8_000];

function notWrittenYet(error: unknown): boolean {
	return (
		(error as { code?: unknown } | null)?.code === "transcript_follow_not_found"
	);
}

/** Reads a followed transcript after the changes its file reports: once the
 * follow begins (for what was written before it did), then after each
 * change, at most once per `intervalMs` and never two reads at once; a
 * change during a read is read after it. `read(true)` reads it whole, as a
 * replaced file asks. A follow of a transcript not written yet is tried
 * again a few times (see FOLLOW_RETRY_WAITS_MS); nothing is read until it
 * starts. A follow that ends on its own (`ended`, a final refusal, the last
 * try) says so through `onEnded`, so a later one can start. Returns the
 * function that ends the follow. */
export function followNativeTranscript({
	follow,
	read,
	onEnded = () => {},
	intervalMs = NATIVE_TRANSCRIPT_FOLLOW_INTERVAL_MS,
	retryWaitsMs = FOLLOW_RETRY_WAITS_MS,
	now = Date.now,
}: {
	/** Starts the change reports; resolves to the function that ends them. */
	follow: (
		onMessage: (message: ProviderTranscriptFollowMessage) => void,
	) => Promise<() => void>;
	read: (whole: boolean) => Promise<void>;
	onEnded?: () => void;
	intervalMs?: number;
	retryWaitsMs?: readonly number[];
	now?: () => number;
}): () => void {
	let ended = false;
	let changed = false;
	let whole = false;
	let reading = false;
	let lastReadAt = Number.NEGATIVE_INFINITY;
	let timer: ReturnType<typeof setTimeout> | undefined;
	let retry: ReturnType<typeof setTimeout> | undefined;
	let unfollow: (() => void) | undefined;

	const schedule = () => {
		if (ended || reading || !changed || timer !== undefined) return;
		timer = setTimeout(
			readChanges,
			Math.max(0, lastReadAt + intervalMs - now()),
		);
	};
	const readChanges = () => {
		timer = undefined;
		if (ended || !changed) return;
		const readWhole = whole;
		changed = false;
		whole = false;
		reading = true;
		lastReadAt = now();
		void read(readWhole)
			.catch(() => {})
			.finally(() => {
				reading = false;
				schedule();
			});
	};
	const onMessage = ({ kind }: ProviderTranscriptFollowMessage) => {
		if (kind === "ended") {
			endOnItsOwn();
			return;
		}
		whole ||= kind === "replaced";
		changed = true;
		schedule();
	};
	const start = (attempt: number) => {
		void follow(onMessage).then(
			(stop) => {
				if (ended) {
					stop();
					return;
				}
				unfollow = stop;
				onMessage({ kind: "changed" });
			},
			(error: unknown) => {
				if (ended) return;
				const wait = retryWaitsMs[attempt];
				if (wait === undefined || !notWrittenYet(error)) {
					endOnItsOwn();
					return;
				}
				retry = setTimeout(() => start(attempt + 1), wait);
			},
		);
	};
	const end = () => {
		ended = true;
		if (timer !== undefined) clearTimeout(timer);
		if (retry !== undefined) clearTimeout(retry);
		unfollow?.();
	};
	const endOnItsOwn = () => {
		if (ended) return;
		end();
		onEnded();
	};
	start(0);
	return end;
}

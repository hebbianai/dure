import { joinedTranscriptToolCalls } from "@/lib/agents/chat/nativeAgentChat";
import type {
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

/** The reader's bounds of one read (dure-provider-transcript): a join that
 * would pass them, or the messages a view projects from one read, is read
 * whole instead, which the reader bounds again. */
const MAX_JOINED_TOOL_CALLS = 10_000;
const MAX_JOINED_TEXT_LENGTH = 16 * 1024 * 1024;

function transcriptCursor(value: unknown): value is number {
	return Number.isSafeInteger(value) && (value as number) >= 0;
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

function withinOneRead(
	entries: ProviderConversationActivity["entries"],
	toolCalls: number,
): boolean {
	let text = 0;
	for (const entry of entries) text += entry.text.length;
	return (
		entries.length <= AGENT_TRANSCRIPT_MAX_ENTRIES &&
		toolCalls <= MAX_JOINED_TOOL_CALLS &&
		text <= MAX_JOINED_TEXT_LENGTH
	);
}

/** `newer`, read after `base`'s newer cursor, joined onto `base` as one read
 * (see `joinedTranscriptToolCalls`). `base` itself when nothing was
 * appended; undefined when only a whole read continues: `newer` does not
 * reach back to where `base` ended (it names an older cursor) or names no
 * newer cursor, or the joined read would pass the bounds of one read. */
export function appendNewerTranscriptRead(
	base: ProviderConversationActivity,
	newer: ProviderConversationActivity,
): ProviderConversationActivity | undefined {
	if (newer.olderCursor !== undefined || !transcriptCursor(newer.newerCursor)) {
		return undefined;
	}
	if (
		newer.entries.length === 0 &&
		!holdsAny(newer.tools) &&
		!holdsAny(newer.results) &&
		newer.newerCursor === base.newerCursor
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
	if (!withinOneRead(entries, tools.length)) return undefined;
	return {
		...base,
		entries,
		finalResponse: joinedFinalResponse(base, newer),
		tools,
		newerCursor: newer.newerCursor,
	};
}

/** The next read of a followed transcript: what was appended since `base`,
 * joined onto it, when `base` names where that starts; otherwise, or when
 * that read fails or cannot join (the file was rewritten or grew past one
 * read), the whole newest read. `read(after)` reads after a newer cursor,
 * `read()` the newest read. */
export async function readFollowedTranscript(
	base: ProviderConversationActivity,
	read: (after?: number) => Promise<ProviderConversationActivity>,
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
 * replaced file asks; after `ended` nothing more is read. A follow of a
 * transcript not written yet is tried again a few times (see
 * FOLLOW_RETRY_WAITS_MS); nothing is read until it starts. Returns the
 * function that ends the follow. */
export function followNativeTranscript({
	follow,
	read,
	intervalMs = NATIVE_TRANSCRIPT_FOLLOW_INTERVAL_MS,
	retryWaitsMs = FOLLOW_RETRY_WAITS_MS,
	now = Date.now,
}: {
	/** Starts the change reports; resolves to the function that ends them. */
	follow: (
		onMessage: (message: ProviderTranscriptFollowMessage) => void,
	) => Promise<() => void>;
	read: (whole: boolean) => Promise<void>;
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
			end();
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
				const wait = retryWaitsMs[attempt];
				if (ended || wait === undefined || !notWrittenYet(error)) return;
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
	start(0);
	return end;
}

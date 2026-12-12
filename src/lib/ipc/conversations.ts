// ipc/conversations — provider 대화 목록(재개).
//
// ipc.ts 도메인 분할 1단계(2026-08-01): 내용은 구 src/lib/ipc.ts에서 그대로
// 옮겨졌고, 소비자는 barrel(src/lib/ipc.ts)을 통해 기존 경로를 유지한다.
// invoke 래퍼는 이 디렉토리에만 둔다(architecture fitness 게이트가 강제).

import { Channel, invoke } from "@tauri-apps/api/core";
import type { ProviderConversationTranscriptV1 } from "../../../cli/lib/agent-transcript.mjs";
import type { SshConnectOpts } from "./sessions";
import type { InlineImage } from "./system";

// ---------- conversations (resume) ----------

export interface Conversation {
	id: string;
	title: string;
	mtime: number; // unix secs
}

export interface ConversationCredentialProfile {
	referenceId: string;
	directory: string;
}

export interface ProviderConversationMetadataTarget {
	provider: string;
	conversationId: string;
	cwd: string;
	credentialProfile?: ConversationCredentialProfile;
	/** Remote change token from the previous observation; local reads ignore it. */
	observed?: string;
}

/** A message the provider recorded as the user's, as the transcript reader
 * gives it: as it was sent, with an origin when the person didn't write it. */
export type ProviderRecordedPrompt =
	ProviderConversationTranscriptV1["entries"][number];

export interface ProviderConversationMetadata {
	title: string | null;
	activityAt: string | null;
	/** Bounded provider user messages, oldest first; absent on older adapters. */
	recentPrompts?: readonly ProviderRecordedPrompt[];
	/** Remote only: the transcript still matches the echoed token, so the
	 * previous observation stands and the other fields are absent. */
	unchanged?: boolean;
	/** Remote only: opaque change token to echo on the next lookup. */
	observed?: string;
}

export type ProviderConversationTranscript = ProviderConversationTranscriptV1;

export type ProviderToolCallState =
	| "running"
	| "completed"
	| "failed"
	| "canceled";

/** One tool call the agent made between the transcript's messages, as this
 * desktop read it from the provider's own records. The input is bounded and
 * the output stays in the terminal. */
export interface ProviderToolCall {
	/** How many of the transcript's `entries` come before this call. */
	afterEntries: number;
	callId: string;
	/** The provider's tool name (`Bash`, `Read`…), or a Codex item kind
	 * (`commandExecution`, `fileChange`…). */
	name: string;
	state: ProviderToolCallState;
	input: unknown;
}

/** A transcript read with `includeTools`. Older desktops answer without
 * `tools`, and so does a conversation without tool calls. */
export interface ProviderConversationActivity
	extends ProviderConversationTranscriptV1 {
	tools?: unknown;
	/** Where older records begin: the cursor an older page reads `before`,
	 * a byte offset in a transcript file or a place the provider's runtime
	 * names (OpenCode's: a message's creation time). Absent once the read
	 * reaches the transcript's start. */
	olderCursor?: number;
	/** Where newer records begin: just past the last whole record of a read
	 * that reaches the transcript's end, in the file it read, where a read
	 * `after` it continues. Absent on older pages and on a transcript only
	 * read whole (Pi's). */
	newerCursor?: NewerTranscriptCursor;
	/** What a read to the end holds in the units of one read's bounds. */
	size?: { textBytes: number; toolBytes: number };
	/** How calls an earlier read holds ended, by the results a read `after`
	 * its `newerCursor` holds (`{ callId, state }`); checked where shown. */
	results?: unknown;
}

export const listConversations = (
	cwd: string,
	provider: string,
	credentialProfile?: ConversationCredentialProfile,
) =>
	invoke<Conversation[]>("list_conversations", {
		cwd,
		provider,
		credentialProfile: credentialProfile ?? null,
	});

/** Resolve exact provider-owned titles and activity in one bounded local request.
 * Results are positional so this filesystem adapter never needs Agent ids. */
export const providerConversationMetadata = (
	targets: readonly ProviderConversationMetadataTarget[],
) =>
	invoke<Array<ProviderConversationMetadata | null>>(
		"provider_conversation_metadata",
		{
			targets,
		},
	);

/** The same exact lookups on one registered SSH host. Only the reviewed
 * relative credential root crosses the SSH boundary; results stay positional. */
export const sshProviderConversationMetadata = (
	opts: SshConnectOpts,
	targets: readonly ProviderConversationMetadataTarget[],
) =>
	invoke<Array<ProviderConversationMetadata | null>>(
		"ssh_provider_conversation_metadata",
		{ opts, targets },
	);

export function readProviderConversationTranscript(
	provider: string,
	conversationId: string,
): Promise<ProviderConversationTranscript>;
/** With `includeTools`, the answer also carries the tool calls between the
 * messages; the entries are the same either way. `before` reads the older
 * page that ends at an earlier answer's `olderCursor`, `after` what the
 * provider appended since an earlier answer's `newerCursor`. */
export function readProviderConversationTranscript(
	provider: string,
	conversationId: string,
	options: ProviderTranscriptToolRead,
): Promise<ProviderConversationActivity>;
export function readProviderConversationTranscript(
	provider: string,
	conversationId: string,
	options?: ProviderTranscriptToolRead,
) {
	return invoke<ProviderConversationActivity>(
		"read_provider_conversation_transcript",
		options?.includeTools
			? {
					provider,
					conversationId,
					includeTools: true,
					...(options.before === undefined ? {} : { before: options.before }),
					...(options.after === undefined ? {} : { after: options.after }),
				}
			: { provider, conversationId },
	);
}

/** The bytes of the images one person's message holds: the record its
 * attachments name, read once for all of them from the conversation's
 * transcript on this desktop. Each image is in its place, or null when it
 * cannot be shown (not inline, not a shown type, past the size bounds). */
export const readProviderTranscriptImages = (
	provider: string,
	conversationId: string,
	record: number,
) =>
	invoke<Array<InlineImage | null>>("read_provider_transcript_images", {
		provider,
		conversationId,
		record,
	});

/** Where newer records begin in a transcript file: an offset in the file
 * the read was taken from. */
export interface NewerTranscriptCursor {
	offset: number;
	file: string;
}

/** A tool read: the newest records, the older page `before` an earlier
 * answer's `olderCursor`, or what was appended `after` its `newerCursor`. */
export type ProviderTranscriptToolRead =
	| { includeTools: true; before?: number; after?: never }
	| { includeTools: true; after?: NewerTranscriptCursor; before?: never };

/** What a followed transcript tells its view: read what was appended, read
 * it whole (the provider replaced the file), or nothing more comes. */
export type ProviderTranscriptFollowMessage = {
	kind: "changed" | "replaced" | "ended";
};

/** Why the desktop did not follow a transcript: one its provider has not
 * written yet (`transcript_follow_not_found`), one only read whole
 * (`_unsupported`), a desktop already following all it can (`_capacity`),
 * or one it could not watch (`_failed`, `_unavailable`). */
export interface ProviderTranscriptFollowError {
	code: string;
	message: string;
}

const FOLLOW_MESSAGE_KINDS: ReadonlySet<string> = new Set([
	"changed",
	"replaced",
	"ended",
]);

function followMessage(
	value: unknown,
): ProviderTranscriptFollowMessage | undefined {
	const kind = (value as { kind?: unknown } | null)?.kind;
	return typeof kind === "string" && FOLLOW_MESSAGE_KINDS.has(kind)
		? { kind: kind as ProviderTranscriptFollowMessage["kind"] }
		: undefined;
}

/** This page's generation, which its follows carry so that one asked for
 * by a page that has since reloaded is refused. Asked once per page. */
let followPage: Promise<number> | undefined;

/** This page's generation, as the app's one page registry has it: a follow or
 * a watch started by a page that has since reloaded is refused. Asked once
 * per page. */
export function pageGeneration(): Promise<number> {
	followPage ??= invoke<number>("transcript_follow_page").catch((error) => {
		followPage = undefined;
		throw error;
	});
	return followPage;
}

/** Follows the provider's transcript file for this page (see
 * `follow_provider_conversation_transcript`): `onMessage` hears each change
 * until the follow ends. Resolves to the function that ends it; rejects with
 * a `ProviderTranscriptFollowError`. */
export async function followProviderConversationTranscript(
	provider: string,
	conversationId: string,
	onMessage: (message: ProviderTranscriptFollowMessage) => void,
): Promise<() => void> {
	const page = await pageGeneration();
	let open = true;
	const channel = new Channel<unknown>();
	channel.onmessage = (value) => {
		const message = followMessage(value);
		if (open && message) onMessage(message);
	};
	const followId = await invoke<number>(
		"follow_provider_conversation_transcript",
		{ page, provider, conversationId, onMessage: channel },
	);
	return () => {
		if (!open) return;
		open = false;
		void invoke("unfollow_provider_conversation_transcript", {
			followId,
		}).catch(() => {});
	};
}

export type BackgroundWorkKind = "subagent" | "workflow" | "shell" | "monitor";

/** One piece of an agent's background work, as the desktop read it from the
 * provider's records behind the Host's facts. */
export interface BackgroundWorkItem {
	id: string;
	kind: BackgroundWorkKind;
	/** The model-written description; never a command. */
	label?: string | null;
	startedUnixMs: number;
	steps?: { done: number; total: number } | null;
	tokens?: number | null;
	/** When a running item last wrote to its own records; absent when they
	 *  say nothing about it (a shell). */
	lastActivityUnixMs?: number;
	/** How and when it ended; absent while it runs. */
	end?: {
		outcome: "completed" | "failed" | "stopped";
		endedUnixMs: number;
	};
}

export interface BackgroundWorkList {
	/** The running items, newest first, at most 64. */
	items: BackgroundWorkItem[];
	/** Every running item, including those cut from `items`. */
	counts: {
		subagents: number;
		workflows: number;
		shells: number;
		monitors: number;
	};
	truncated: boolean;
	/** Items that ended since the earliest running one started, the most
	 *  recently ended first, at most 64 (`BackgroundWorkList::beside_running`).
	 *  Absent when none has, and while nothing runs. */
	ended?: BackgroundWorkItem[];
}

export const readAgentBackgroundWork = (
	workspaceId: string,
	sessionId: string,
) =>
	invoke<BackgroundWorkList>("read_agent_background_work", {
		workspaceId,
		sessionId,
	});

export const sshListConversations = (opts: {
	id?: string;
	connectOpts?: SshConnectOpts;
	cwd: string;
	provider: string;
	credentialProfile?: ConversationCredentialProfile;
}) =>
	invoke<Conversation[]>("ssh_list_conversations", {
		id: opts.id ?? null,
		opts: opts.connectOpts ?? null,
		cwd: opts.cwd,
		provider: opts.provider,
		credentialProfile: opts.credentialProfile ?? null,
	});

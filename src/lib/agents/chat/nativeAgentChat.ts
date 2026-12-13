import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import type { AgentChatDraft } from "@/lib/agents/chat/agentChatDraftStoreSlice";
import type {
	AgentTimelinePageV1,
	AgentTimelineRowV1,
} from "@/lib/agents/chat/agentConversationContract";
import { transcriptMessageImages } from "@/lib/agents/chat/messageImages";
import { dureNoticeRow } from "@/lib/agents/dureNotice";
import { isCanonicalDecimalString } from "@/lib/decimalString";
import { t } from "@/lib/i18n";
import type {
	ProviderConversationActivity,
	ProviderToolCall,
	ProviderToolCallState,
} from "@/lib/ipc/conversations";
import { recordedConversationEpoch } from "@/lib/terminal/terminalBinding";
import type { Agent } from "@/types";
import {
	type AgentTranscriptEntryV1,
	agentTranscriptFromProvider,
	nativeAgentTranscriptSource,
	type ProviderConversationTranscriptV1,
	type ProviderTranscriptSource,
} from "../../../../cli/lib/agent-transcript.mjs";

/** Observer chat for a native terminal Agent (Claude Code / Codex TUI). The
 * provider-owned transcript is the only source of rows and the Host's prompt
 * admission the only input path; nothing here owns the process. */

const TIMELINE_EPOCH = "provider-transcript-v1";
const PENDING_ITEM_ID = "native-pending-prompt";
const QUEUED_ITEM_ID = "native-queued-prompt";

/** One transcript read, fenced to the Host completion count it was read at. */
export interface NativeAgentChatSnapshot {
	readonly transcript: ProviderConversationActivity;
	readonly turnCompletedCount: string | undefined;
	/** The refresh cursor this read answered; a view that mounts again at the
	 * same cursor reuses the read instead of repeating it. */
	readonly cursor?: string;
}

/** A prompt the Host confirmed writing that the transcript has not shown yet. */
export interface NativeAgentChatPendingPrompt {
	/** The prompt written (`nativeAgentPromptText`). */
	readonly text: string;
	/** What the send took from the draft: its text as typed and the files it
	 * attached, which leave the draft once the send is done with
	 * (`nativeAgentDraftAfterSend`). */
	readonly draft: AgentChatDraft;
	readonly sentAtMs: number;
	/** What the person had said in the newest read that did not show it, or at
	 * its send: none of it is this prompt. Null when none had loaded then. */
	readonly saidBefore: readonly string[] | null;
	/** A read showed it; a later one that starts further on may not. */
	readonly shown?: boolean;
	/** The Host's count at its send, or at the newest read when it was
	 * released. */
	readonly turnCompletedCountBefore: string | undefined;
	/** The provider is done without the transcript showing the prompt
	 * (`nativeAgentChatPendingReleased`). It holds nothing more; the row stays
	 * as a sent message until a read shows it or the next turn is over, and
	 * one the composer waited for only until the next send. */
	readonly released?: boolean;
	/** Sent while the agent worked: its provider queued the text or will
	 * steer the turn with it, so it shows queued at the end of the running
	 * turn until a read shows where the agent took it up. */
	readonly whileWorking?: boolean;
	/** The send came back unconfirmed, so the composer kept its draft; the
	 * draft is cleared once the prompt is seen (`nativeAgentChatSeenUnconfirmed`). */
	readonly unconfirmed?: boolean;
}

/** A prompt sent while the agent works that it has not taken up yet. */
function nativeAgentChatPendingQueued(
	pending: Pick<NativeAgentChatPendingPrompt, "released" | "whileWorking">,
): boolean {
	return pending.whileWorking === true && !pending.released;
}

/** Whether the composer waits for a prompt: one that starts a turn, and one
 * that came back unconfirmed. The others stand in the provider's queue. */
function holdsComposer(
	prompt: Pick<NativeAgentChatPendingPrompt, "whileWorking" | "unconfirmed">,
): boolean {
	return prompt.whileWorking !== true || prompt.unconfirmed === true;
}

/** The sent prompts once the provider is done: with its queue, since a moment
 * after their send, or with everything, through the idle grace. What no read
 * showed by then holds nothing more. `turnCompletedCount` is the Host's
 * count then. */
export function nativeAgentChatPendingReleased(
	pending: readonly NativeAgentChatPendingPrompt[],
	turnCompletedCount: string | undefined,
	by: "grace" | { readonly queueEmptySinceMs: number },
): readonly NativeAgentChatPendingPrompt[] {
	const ends = (prompt: NativeAgentChatPendingPrompt) =>
		!prompt.released &&
		(by === "grace" ||
			(!holdsComposer(prompt) && prompt.sentAtMs <= by.queueEmptySinceMs));
	if (!pending.some(ends)) return pending;
	return pending.map((prompt) =>
		ends(prompt)
			? {
					...prompt,
					released: true,
					turnCompletedCountBefore:
						turnCompletedCount ?? prompt.turnCompletedCountBefore,
				}
			: prompt,
	);
}

/** The sent prompts to wait for once `sent` joins those the newest read has
 * not shown (`live`), in the order they were sent. A released one the
 * composer waited for is done with, and so is one sent before any read that
 * this one ends with. One released from the queue may have run just now, so
 * the next read can still show it. */
export function nativeAgentChatPendingAfterSend(
	live: readonly NativeAgentChatPendingPrompt[],
	snapshot: NativeAgentChatSnapshot | undefined,
	sent: Omit<NativeAgentChatPendingPrompt, "saidBefore">,
): readonly NativeAgentChatPendingPrompt[] {
	const waiting = live.filter(
		(prompt) => !prompt.released || !holdsComposer(prompt),
	);
	if (!snapshot) return [...waiting, { ...sent, saidBefore: null }];
	const echoed = nativeAgentChatPendingEchoed(waiting, snapshot.transcript);
	const saidBefore = userTexts(snapshot.transcript);
	return [...waiting.filter((prompt) => !echoed.has(prompt)), sent].map(
		(prompt) => ({ ...prompt, saidBefore }),
	);
}

function sameTexts(left: readonly string[], right: readonly string[]) {
	return (
		left.length === right.length &&
		left.every((text, index) => text === right[index])
	);
}

/** Where what `read` adds to `before` starts. A read of a long conversation is
 * bounded and may start further on: it then holds the end of `before` first.
 * One that holds none of it adds nothing that could be told apart. */
function addedFrom(before: readonly string[], read: readonly string[]): number {
	for (let dropped = 0; dropped < before.length; dropped += 1) {
		const kept = before.length - dropped;
		if (kept > read.length) continue;
		let index = 0;
		while (index < kept && before[dropped + index] === read[index]) index += 1;
		if (index === kept) return kept;
	}
	return before.length === 0 ? 0 : read.length;
}

/** The sent prompts after a read: one that shows there is marked, and the
 * others are looked for past it from now on. A prompt shows as an entry with
 * its text, one entry for one prompt, wherever it stands among the new ones:
 * a command waits for the turn to end while the messages sent after it are
 * taken up. A provider may record a command as the text it stands for; the
 * turn a prompt started holds it, so there the first new entry that is no
 * other sent prompt's is its own. Plain text is never recorded as a command:
 * that is one someone ran in the terminal, which starts no turn and so no
 * read. A queued prompt, and one
 * that may never have arrived, shows by its text alone. One sent before any
 * read cannot be told from an earlier message
 * (`nativeAgentChatPendingEchoed`). */
export function nativeAgentChatPendingAfterRead(
	pending: readonly NativeAgentChatPendingPrompt[],
	snapshot: NativeAgentChatSnapshot | undefined,
): readonly NativeAgentChatPendingPrompt[] {
	if (!snapshot || pending.length === 0) return pending;
	const texts = userTexts(snapshot.transcript);
	const waiting = pending
		.filter(({ shown }) => !shown)
		.map(({ text }) => comparableText(text));
	const taken = new Set<number>();
	const read = pending.map((prompt) => {
		if (prompt.shown || prompt.saidBefore === null) return prompt;
		const from = addedFrom(prompt.saidBefore, texts);
		const added = (is: (entry: string) => boolean) =>
			texts.findIndex(
				(entry, index) =>
					index >= from && !taken.has(index) && is(comparableText(entry)),
			);
		const sent = comparableText(prompt.text);
		let at = added((entry) => entry === sent);
		if (at < 0 && !prompt.whileWorking && !prompt.unconfirmed) {
			at = added(
				(entry) =>
					!waiting.includes(entry) && (isCommand(sent) || !isCommand(entry)),
			);
		}
		if (at >= 0) {
			taken.add(at);
			return { ...prompt, shown: true };
		}
		return sameTexts(prompt.saidBefore, texts)
			? prompt
			: { ...prompt, saidBefore: texts };
	});
	return read.some((prompt, index) => prompt !== pending[index])
		? read
		: pending;
}

/** The transcript is re-read when the Host completes a turn and when work
 * starts or stops, never on a timer. A new conversation or terminal
 * generation is a new cursor; an ended conversation, with no count and no
 * work, keeps one. */
export function nativeAgentChatRefreshCursor({
	conversationId,
	terminalEpoch,
	turnCompletedCount,
	working,
}: {
	conversationId: string;
	terminalEpoch: string | undefined;
	turnCompletedCount: string | undefined;
	working: boolean;
}): string {
	return JSON.stringify([
		conversationId,
		terminalEpoch ?? null,
		turnCompletedCount ?? null,
		working,
	]);
}

/** Why a provider transcript could not be read: the provider no longer keeps
 * the conversation (`missing`, the reader's not-found answer), or the read
 * failed (`unreadable`). */
export type NativeTranscriptReadFailure = "missing" | "unreadable";

/** The shared transcript reader's answer for a conversation no provider root
 * holds (`dure-provider-transcript`). */
const PROVIDER_CONVERSATION_NOT_FOUND = "provider conversation was not found";

export function nativeTranscriptReadFailure(
	error: unknown,
): NativeTranscriptReadFailure {
	const message = error instanceof Error ? error.message : String(error);
	return message.includes(PROVIDER_CONVERSATION_NOT_FOUND)
		? "missing"
		: "unreadable";
}

/** Local managed native panes route to their recorded control plane, or the
 * local one for records that predate the field. */
export function nativeAgentPromptBackendProfileId(agent: Agent): string {
	const binding = agent.runtimeBinding;
	return (
		(binding?.runtime === "hmux_managed_v1" &&
			binding.source === "local" &&
			binding.backendProfileId) ||
		"local"
	);
}

/** The composer's draft lives in the shared chat draft store, keyed to the
 * pane's Agent rather than one conversation, so it survives pane moves,
 * layout restores, a new terminal generation and a provider-side new chat. */
export function nativeAgentChatDraftIdentity(agent: Agent) {
	return {
		agentId: agent.id,
		backendProfileId: nativeAgentPromptBackendProfileId(agent),
		interactionSessionId: `native:${agent.id}`,
	};
}

/** The owner of a native terminal Agent's runtime-owned chat state: one
 * presentation owner and its recorded conversation of one terminal
 * generation. It is keyed to the Agent's record rather than the live runtime
 * projection, so a momentary drop of the projection does not forget a sent
 * prompt. Every surface that shows the conversation (the pane, the Work
 * view) keys its state with this. */
export function nativeAgentChatOwnerKey(agent: Agent): string {
	const source = nativeAgentTranscriptSource(agent, agent.runtimeBinding);
	return JSON.stringify([
		agentRuntimePresentationOwnerKey(agent),
		source.kind === "local" ? source.conversationId : undefined,
		recordedConversationEpoch(agent.runtimeBinding),
	]);
}

/** How long the runtime must stay at an idle prompt after a send before a
 * prompt nothing has recorded stops holding the composer. Generous on
 * purpose: a loaded desktop can report `working` seconds after the Host
 * wrote the prompt, and releasing too early would reopen the composer while
 * the prompt is still being taken up. */
export const NATIVE_AGENT_PENDING_IDLE_GRACE_MS = 10_000;

/** When sent prompts that neither the transcript nor the Host count has shown
 * are released: a TUI-only input (`/help`, `/status`, `/cost`) is
 * written and answered in the terminal but never opens a turn. The deadline
 * is the grace period counted from the later of the last send and the moment
 * the runtime last became idle. Undefined while the runtime is not idle, or
 * once every prompt was released. */
export function nativeAgentChatPendingIdleDeadline(
	pending: readonly NativeAgentChatPendingPrompt[],
	idleSinceMs: number | undefined,
): number | undefined {
	const held = pending.filter(({ released }) => !released);
	return idleSinceMs === undefined || held.length === 0
		? undefined
		: Math.max(idleSinceMs, ...held.map(({ sentAtMs }) => sentAtMs)) +
				NATIVE_AGENT_PENDING_IDLE_GRACE_MS;
}

/** Text as a comparison sees it: without whitespace, which a provider trims
 * and the transcript reader adds to a shell command (`! git status`), and
 * with composed characters, which macOS takes apart in a file's name. */
function comparableText(text: string): string {
	return text.replace(/\s+/gu, "").normalize("NFC");
}

/** Whether a provider runs the text, as `comparableText` gives it, rather than
 * reading it: a slash command or a shell one. */
function isCommand(text: string): boolean {
	return /^[/!]/u.test(text);
}

/** What the person said in `transcript`, oldest first, as it was recorded: not
 * what Dure wrote for itself (`origin`), such as an inbox wake. */
function userTexts(
	transcript: ProviderConversationTranscriptV1,
): readonly string[] {
	return transcript.entries
		.filter((entry) => entry.role === "user" && entry.origin === undefined)
		.map((entry) => entry.text);
}

/** The prompts sent before any transcript loaded that this one ends with, in
 * the order they were sent. Such a prompt cannot be told apart from an
 * earlier identical one ("continue" after "continue"), so text never settles
 * it: its row is shown once, by the transcript, until the Host count, the
 * next send or the idle grace settles it. */
export function nativeAgentChatPendingEchoed(
	pending: readonly NativeAgentChatPendingPrompt[],
	transcript: ProviderConversationTranscriptV1,
): ReadonlySet<NativeAgentChatPendingPrompt> {
	const early = pending.filter((prompt) => prompt.saidBefore === null);
	const texts = userTexts(transcript);
	for (let held = early.length; held > 0; held -= 1) {
		const echoed = early.slice(0, held);
		const from = texts.length - held;
		if (
			from >= 0 &&
			echoed.every(
				({ text }, index) =>
					comparableText(texts[from + index] ?? "") === comparableText(text),
			)
		) {
			return new Set(echoed);
		}
	}
	return new Set();
}

/** The turns the Host completed since, by the count the snapshot was read
 * at. */
function turnsCompletedSince(
	pending: Pick<NativeAgentChatPendingPrompt, "turnCompletedCountBefore">,
	snapshot: NativeAgentChatSnapshot,
): bigint {
	const before = pending.turnCompletedCountBefore ?? "0";
	const after = snapshot.turnCompletedCount;
	return isCanonicalDecimalString(after) && isCanonicalDecimalString(before)
		? BigInt(after) - BigInt(before)
		: 0n;
}

/** The sent prompts to wait for, in the order they were sent: those no read
 * showed. The end of a turn says nothing of a queued one: Stop hooks run
 * before the provider takes it up, and any number of turns may run first,
 * such as a command's. Of any other it says that the turn it started is
 * over. One that came back unconfirmed may never have arrived and closes the
 * composer meanwhile, so it gets the turn it was sent into and the next. */
export function nativeAgentChatLivePending(
	pending: readonly NativeAgentChatPendingPrompt[],
	snapshot: NativeAgentChatSnapshot | undefined,
): readonly NativeAgentChatPendingPrompt[] {
	const live = pending.filter(
		(prompt) =>
			!prompt.shown &&
			(!snapshot ||
				(nativeAgentChatPendingQueued(prompt)
					? !prompt.unconfirmed || turnsCompletedSince(prompt, snapshot) < 2n
					: turnsCompletedSince(prompt, snapshot) < 1n)),
	);
	return live.length === pending.length ? pending : live;
}

/** A send that came back unconfirmed and that a read has since shown: the
 * draft the composer kept for it goes, so one click cannot queue it twice.
 * Nothing else shows that it arrived, and text that never reached the
 * terminal keeps its draft. */
export function nativeAgentChatSeenUnconfirmed(
	pending: readonly NativeAgentChatPendingPrompt[],
): NativeAgentChatPendingPrompt | undefined {
	return pending.find(({ unconfirmed, shown }) => unconfirmed && shown);
}

/** A refused or failed send: the typed token plus the message the error
 * carried (already translated for refusals raised in the client). */
export interface NativeAgentInputFailure {
	readonly code: string;
	readonly message?: string;
}

export function nativeAgentInputFailure(
	cause: unknown,
): NativeAgentInputFailure {
	const value =
		cause !== null && typeof cause === "object"
			? (cause as { code?: unknown; message?: unknown })
			: undefined;
	const code =
		typeof value?.code === "string" && value.code
			? value.code
			: "agent_runtime_native_input_failed";
	const message =
		typeof value?.message === "string" && value.message.trim()
			? value.message
			: undefined;
	return message ? { code, message } : { code };
}

/** Refusal tokens from `agent_runtime.native.input` and the Host prompt
 * admission. A catalogued token reads as its translated sentence; any other
 * token shows the message its error carried; a bare unknown token renders
 * verbatim. The token stays as the diagnostic detail whenever it is not
 * already the message. */
/** Failures after which the prompt may already be in the terminal: the
 * request was sent and its answer lost. */
const UNCONFIRMED_INPUT: ReadonlySet<string> = new Set([
	"agent_runtime_native_input_unconfirmed",
	"backend_request_deadline_exceeded",
	"backend_request_worker_failed",
	"backend_transport_eof",
	"backend_transport_timeout",
]);

const INPUT_ERROR_COPY: Record<string, string> = {
	...Object.fromEntries(
		[...UNCONFIRMED_INPUT].map((code) => [
			code,
			"agents.nativeChat.error.unconfirmed",
		]),
	),
	agent_runtime_native_changed: "agents.nativeChat.error.changed",
	hmux_agent_prompt_runtime_changed: "agents.nativeChat.error.changed",
	// The Host inspection the send reads its conversation from: nothing was
	// written in either case.
	agent_runtime_native_authority_stale: "agents.nativeChat.error.changed",
	hmux_runtime_identity_changed: "agents.nativeChat.error.changed",
	hmux_descriptor_mismatch: "agents.nativeChat.error.changed",
	hmux_agent_runtime_state_mismatch: "agents.nativeChat.error.changed",
	hmux_provider_conversation_identity_mismatch:
		"agents.nativeChat.error.changed",
	hmux_descriptor_unavailable: "agents.nativeChat.error.refused",
	hmux_descriptor_timeout: "agents.nativeChat.error.refused",
	hmux_descriptor_malformed: "agents.nativeChat.error.refused",
	agent_runtime_native_conversation_missing:
		"agents.nativeChat.error.conversationMissing",
	agent_runtime_native_request_invalid:
		"agents.nativeChat.error.requestInvalid",
	hmux_agent_prompt_refused: "agents.nativeChat.error.refused",
	hmux_input_draft_pending: "agents.nativeChat.error.terminalDraft",
};

/** Whether a failed send may still have reached the terminal: the composer
 * then holds it like a sent prompt, so the provider never queues it twice,
 * and keeps the draft in case it did not. */
export function nativeAgentInputMayHaveBeenWritten({
	code,
}: NativeAgentInputFailure): boolean {
	return UNCONFIRMED_INPUT.has(code);
}

export function presentNativeAgentInputError({
	code,
	message,
}: NativeAgentInputFailure): {
	readonly message: string;
	readonly detail?: string;
} {
	const key = INPUT_ERROR_COPY[code];
	if (key) return { message: t(key), detail: code };
	return message && message !== code
		? { message, detail: code }
		: { message: code };
}

const TOOL_CALL_STATES: ReadonlySet<string> = new Set<ProviderToolCallState>([
	"running",
	"completed",
	"failed",
	"canceled",
]);
const MAX_TOOL_ID_LENGTH = 256;

function boundedToolText(value: unknown): value is string {
	return (
		typeof value === "string" &&
		value.length > 0 &&
		value.length <= MAX_TOOL_ID_LENGTH
	);
}

/** The tool calls of one transcript read, checked at the boundary: a call
 * that is malformed, repeats an earlier call's id or sits outside the read's
 * messages is left out on its own, so one bad record never costs the
 * conversation. Kept in transcript order. */
export function nativeTranscriptToolCalls(
	tools: unknown,
	entryCount: number,
): ProviderToolCall[] {
	if (!Array.isArray(tools)) return [];
	const calls: ProviderToolCall[] = [];
	const seen = new Set<string>();
	for (const candidate of tools) {
		if (typeof candidate !== "object" || candidate === null) continue;
		const { afterEntries, callId, name, state, input } = candidate as Record<
			string,
			unknown
		>;
		if (
			!Number.isSafeInteger(afterEntries) ||
			(afterEntries as number) < 0 ||
			(afterEntries as number) > entryCount ||
			!boundedToolText(callId) ||
			!boundedToolText(name) ||
			typeof state !== "string" ||
			!TOOL_CALL_STATES.has(state) ||
			seen.has(callId)
		) {
			continue;
		}
		seen.add(callId);
		calls.push({
			afterEntries: afterEntries as number,
			callId,
			name,
			state: state as ProviderToolCallState,
			input: input ?? null,
		});
	}
	return calls.sort((left, right) => left.afterEntries - right.afterEntries);
}

/** How calls an earlier read holds ended, by the results a read after its
 * newer cursor holds, checked at the boundary like its calls: a malformed
 * result is left out on its own, and the newer of two results for one call
 * wins. */
function nativeTranscriptToolResults(
	results: unknown,
): Map<string, ProviderToolCallState> {
	const ended = new Map<string, ProviderToolCallState>();
	if (!Array.isArray(results)) return ended;
	for (const candidate of results) {
		if (typeof candidate !== "object" || candidate === null) continue;
		const { callId, state } = candidate as Record<string, unknown>;
		if (
			boundedToolText(callId) &&
			typeof state === "string" &&
			TOOL_CALL_STATES.has(state)
		) {
			ended.set(callId, state as ProviderToolCallState);
		}
	}
	return ended;
}

/** One read's share of a join: how many messages it holds, its calls and
 * the results it holds for earlier reads' calls (see `results`). */
export interface NativeTranscriptReadCalls {
	readonly entryCount: number;
	readonly tools: unknown;
	readonly results?: unknown;
}

/** The calls of consecutive transcript reads, oldest first, as one read
 * holds them: each read is checked on its own and its calls sit after the
 * messages of the reads before it; a call a later read records again keeps
 * its place and takes the newer state, as the reader does within one read;
 * and a later read's results end the earlier reads' calls. Every join of
 * reads (older pages above the newest read, what was appended below it)
 * goes through here. */
export function joinedTranscriptToolCalls(
	reads: readonly NativeTranscriptReadCalls[],
): ProviderToolCall[] {
	const tools: ProviderToolCall[] = [];
	const position = new Map<string, number>();
	let before = 0;
	for (const read of reads) {
		for (const [callId, state] of nativeTranscriptToolResults(read.results)) {
			const earlier = position.get(callId);
			if (earlier !== undefined) {
				tools[earlier] = { ...(tools[earlier] as ProviderToolCall), state };
			}
		}
		for (const call of nativeTranscriptToolCalls(read.tools, read.entryCount)) {
			const earlier = position.get(call.callId);
			if (earlier === undefined) {
				position.set(call.callId, tools.length);
				tools.push({ ...call, afterEntries: before + call.afterEntries });
			} else {
				tools[earlier] = {
					...(tools[earlier] as ProviderToolCall),
					state: call.state,
					input: call.input,
				};
			}
		}
		before += read.entryCount;
	}
	return tools;
}

/** Transcript reads joined oldest first, as one read (see
 * `joinedTranscriptToolCalls`); each read's messages are checked on their
 * own. */
function joinedTranscriptReads(
	source: ProviderTranscriptSource,
	reads: readonly ProviderConversationActivity[],
) {
	const projected = reads.map((read) => ({
		read,
		entries: agentTranscriptFromProvider({
			source,
			transcript: read,
			entryLimit: null,
		}).entries,
	}));
	return {
		entries: projected.flatMap(({ entries }) => entries),
		tools: joinedTranscriptToolCalls(
			projected.map(({ read, entries }) => ({
				entryCount: entries.length,
				tools: read.tools,
				results: read.results,
			})),
		),
	};
}

/** What one message of a provider transcript shows as: Dure's inbox wake and
 * its notices (given while the agent ran in Chat) are their own kinds of
 * row, never the person's message. */
function messageBody(
	source: ProviderTranscriptSource,
	entry: Extract<AgentTranscriptEntryV1, { kind: "message" }>,
	readHere: boolean,
): AgentTimelineRowV1["item"]["body"] {
	if (entry.origin) {
		return {
			type: entry.origin.kind,
			agentId: source.agentId,
			reference: entry.origin.reference,
			messages: entry.origin.messages,
		};
	}
	const notice = dureNoticeRow(entry.role, entry.text);
	if (notice) return notice;
	const images = readHere
		? transcriptMessageImages(source, entry.attachments)
		: [];
	return {
		type: "message",
		role: entry.role,
		markdown: entry.text,
		...(images.length > 0 ? { images } : {}),
	};
}

function row(
	sequence: number,
	item: Omit<AgentTimelineRowV1["item"], "providerMessageId">,
): AgentTimelineRowV1 {
	return {
		cursor: { epoch: TIMELINE_EPOCH, sequence },
		item: { ...item, providerMessageId: null },
	};
}

/** Projects the bounded provider transcript into the timeline page the shared
 * chat rows already render. Each user message opens a turn; the newest turn
 * stays open while the Agent works. A Host-confirmed prompt the transcript
 * does not yet hold closes that turn and opens a pending one, which stays
 * open until the prompt is released (then it reads as a sent message). A
 * prompt the transcript already ends with (`nativeAgentChatPendingEchoed`)
 * is shown once. Prompts queued while the agent worked
 * (`nativeAgentChatPendingQueued`) are queued inputs instead, which the
 * timeline shows after the conversation in the order they were sent
 * (`splitWaitingInputs`), until the transcript shows where the agent took
 * them up. Tool calls read with the
 * transcript sit
 * between the messages they were made between, so the shared rows collapse
 * each run of them into one burst line; a call without a recorded result
 * reads as running only in the newest turn and as canceled in an earlier
 * one. When this desktop read the transcript itself (`readHere`), a
 * person's message names the images its record holds
 * (`transcriptMessageImages`), which a row reads when it shows them; a page a
 * backend read names files on that backend, so its messages name none. While
 * the Agent works its open turn is the page's `activeTurn`. Provider
 * entries carry no timestamps, so durations stay unset rather than
 * invented.
 *
 * `older` are the older pages loaded above the newest read (oldest first; see
 * `providerHistoryPages`). While older records remain, a view that can read
 * them offers them (`hasMore`); only one that cannot marks the history as
 * partly unavailable. */
export function nativeAgentChatPage({
	source,
	transcript,
	older = [],
	canLoadOlder = false,
	terminalEpoch,
	working,
	pending = [],
	readHere = false,
}: {
	source: ProviderTranscriptSource;
	transcript: ProviderConversationActivity;
	older?: readonly ProviderConversationActivity[];
	canLoadOlder?: boolean;
	/** This desktop read these pages from its own transcript files. */
	readHere?: boolean;
	/** Absent for an ended conversation whose record names no generation:
	 * the conversation is then its own. */
	terminalEpoch: string | undefined;
	working: boolean;
	/** The sent prompts the transcript does not yet hold, in order. */
	pending?: readonly NativeAgentChatPendingPrompt[];
}): AgentTimelinePageV1 {
	const reads = [...older, transcript];
	const { entries, tools } = joinedTranscriptReads(source, reads);
	const olderCursor = reads[0]?.olderCursor;
	const rows: AgentTimelineRowV1[] = [];
	let turnId: string | null = null;
	const push = (item: Omit<AgentTimelineRowV1["item"], "providerMessageId">) =>
		rows.push(row(rows.length + 1, item));
	// Provider turns open and close at 0: without provider timestamps the
	// projection's worked-for duration stays 0 and is never shown.
	const closeTurn = () => {
		if (turnId === null) return;
		push({
			itemId: `${turnId}:completed`,
			turnId,
			clientMessageId: turnId,
			body: { type: "lifecycle", state: "turn_completed", detail: null },
			createdAtMs: 0,
		});
		turnId = null;
	};
	const openTurn = (id: string, createdAtMs: number) => {
		closeTurn();
		turnId = id;
		push({
			itemId: `${id}:started`,
			turnId: id,
			clientMessageId: id,
			body: { type: "lifecycle", state: "turn_started", detail: null },
			createdAtMs,
		});
	};

	if (olderCursor !== undefined && !canLoadOlder) {
		push({
			itemId: "native-history-boundary",
			turnId: null,
			clientMessageId: null,
			body: {
				type: "history_boundary",
				reason: "provider_transcript_bounded",
				requestedAfterProviderSequence: 0,
				droppedThroughProviderSequence: 0,
			},
			createdAtMs: 0,
		});
	}
	// Only the newest turn can still have a call running in it (or waiting on
	// an approval); an earlier turn's call without a result was cut off.
	let newestTurnStart = 0;
	entries.forEach((entry, index) => {
		if (entry.kind === "message" && entry.role === "user") {
			newestTurnStart = index + 1;
		}
	});
	let nextTool = 0;
	const pushToolsThrough = (position: number) => {
		for (; nextTool < tools.length; nextTool += 1) {
			const tool = tools[nextTool] as ProviderToolCall;
			if (tool.afterEntries > position) return;
			push({
				itemId: `native-tool:${tool.callId}`,
				turnId,
				clientMessageId: turnId,
				body: {
					type: "tool",
					toolCallId: tool.callId,
					name: tool.name,
					state:
						tool.state === "running" && tool.afterEntries < newestTurnStart
							? "canceled"
							: tool.state,
					input: tool.input,
					output: null,
				},
				createdAtMs: 0,
			});
		}
	};
	entries.forEach((entry, index) => {
		pushToolsThrough(index);
		if (entry.kind !== "message" || !entry.text.trim()) return;
		if (entry.role === "user") openTurn(`native-turn:${index + 1}`, 0);
		push({
			itemId: `native-entry:${index + 1}`,
			turnId,
			clientMessageId: turnId,
			body: messageBody(source, entry, readHere),
			createdAtMs: 0,
		});
	});
	pushToolsThrough(entries.length);
	// A prompt waiting to open its turn keeps that turn open.
	let opensTurn = false;
	const echoed = nativeAgentChatPendingEchoed(pending, transcript);
	for (const prompt of pending) {
		if (echoed.has(prompt)) continue;
		// Sends never share a moment: each waits for the one before.
		const createdAtMs = prompt.sentAtMs;
		if (nativeAgentChatPendingQueued(prompt)) {
			push({
				itemId: `${QUEUED_ITEM_ID}:${createdAtMs}`,
				turnId,
				clientMessageId: turnId,
				body: { type: "queued_input", state: "queued", markdown: prompt.text },
				createdAtMs,
			});
			continue;
		}
		const itemId = `${PENDING_ITEM_ID}:${createdAtMs}`;
		openTurn(itemId, createdAtMs);
		push({
			itemId,
			turnId,
			clientMessageId: turnId,
			body: { type: "message", role: "user", markdown: prompt.text },
			createdAtMs,
		});
		opensTurn ||= !prompt.released;
	}
	if (!working && !opensTurn) closeTurn();
	// The turn the agent works on is the live one the shared rows mark.
	const activeTurn =
		working && turnId !== null ? { turnId, clientMessageId: turnId } : null;

	return {
		binding: {
			schemaVersion: 1,
			interactionSessionId: `native:${source.agentId}:${source.conversationId}`,
			agentId: source.agentId,
			providerId: source.provider,
			executionProfile: { kind: "provider_default" },
			providerConversationRef: source.conversationId,
			runtime: {
				runtimeGeneration: terminalEpoch ?? source.conversationId,
				providerEpoch: "native",
			},
			timelineEpoch: TIMELINE_EPOCH,
			bindingRevision: 1,
			// A newer read with an older cursor is never whole on its own; the
			// joined history is when its oldest read reaches the start whole.
			historyComplete:
				olderCursor === undefined && reads[0]?.historyComplete === true,
			createdAtMs: 0,
			updatedAtMs: 0,
		},
		rows,
		liveText: [],
		pendingRequests: [],
		activeTurn,
		latestFailure: null,
		recovery: null,
		goal: null,
		finalCursor: { epoch: TIMELINE_EPOCH, sequence: rows.length },
		hasMore: olderCursor !== undefined && canLoadOlder,
	};
}

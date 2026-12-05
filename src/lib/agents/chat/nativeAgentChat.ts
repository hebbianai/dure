import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { AgentChatDraft } from "@/lib/agents/chat/agentChatDraftStoreSlice";
import type {
	AgentTimelinePageV1,
	AgentTimelineRowV1,
} from "@/lib/agents/chat/agentConversationContract";
import { transcriptMessageImages } from "@/lib/agents/chat/messageImages";
import { hostPromptTakesMessage } from "@/lib/agents/hostPromptAdmission";
import type { AgentInputWhileWorking } from "@/lib/agents/providerInputWhileWorking";
import {
	compareDecimalStrings,
	isCanonicalDecimalString,
} from "@/lib/decimalString";
import { t } from "@/lib/i18n";
import type {
	ProviderConversationActivity,
	ProviderToolCall,
	ProviderToolCallState,
} from "@/lib/ipc/conversations";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { recordedConversationEpoch } from "@/lib/terminal/terminalBinding";
import type { Agent } from "@/types";
import {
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
	/** User entries in the newest transcript at send time; null if none loaded. */
	readonly userEntriesAtSend: number | null;
	readonly turnCompletedCountAtSend: string | undefined;
	/** The runtime stayed idle through the grace period without the
	 * transcript or the Host count showing the prompt. The composer reopens;
	 * the row stays as a sent message until a read or a newer send replaces
	 * it. */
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

export function nativeTranscriptUserEntries(
	transcript: ProviderConversationTranscriptV1,
): number {
	return transcript.entries.filter((entry) => entry.role === "user").length;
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

/** When a pending prompt that neither the transcript nor the Host count has
 * shown releases the composer: a TUI-only input (`/help`, `/status`,
 * `/cost`) is written and answered in the terminal but never opens a turn.
 * The deadline is the grace period counted from the later of the send and
 * the moment the runtime last became idle. Undefined while the runtime is
 * not idle, or once the prompt was released. */
export function nativeAgentChatPendingIdleDeadline(
	pending: Pick<NativeAgentChatPendingPrompt, "sentAtMs" | "released">,
	idleSinceMs: number | undefined,
): number | undefined {
	return idleSinceMs === undefined || pending.released
		? undefined
		: Math.max(pending.sentAtMs, idleSinceMs) +
				NATIVE_AGENT_PENDING_IDLE_GRACE_MS;
}

/** Text as a comparison sees it: whitespace runs collapsed, ends trimmed. */
function comparableText(text: string): string {
	return text.replace(/\s+/gu, " ").trim();
}

function trailingUserText(
	transcript: ProviderConversationTranscriptV1,
): string | undefined {
	for (let index = transcript.entries.length - 1; index >= 0; index -= 1) {
		const entry = transcript.entries[index];
		if (entry.role === "user") return comparableText(entry.text);
	}
	return undefined;
}

/** A prompt sent before any transcript loaded cannot be told apart from an
 * earlier identical prompt ("continue" after "continue"), so text never
 * settles it. When the transcript already ends with the same text, the row
 * is shown once and the composer stays closed until the Host count or the
 * idle grace settles it. */
export function nativeAgentChatPendingEchoed(
	pending: Pick<NativeAgentChatPendingPrompt, "text" | "userEntriesAtSend">,
	transcript: ProviderConversationTranscriptV1,
): boolean {
	return (
		pending.userEntriesAtSend === null &&
		trailingUserText(transcript) === comparableText(pending.text)
	);
}

/** The pending prompt is gone once the transcript holds a newer user entry
 * than at send time, or once the Host completed a turn after the send and
 * the transcript read at that count still lacks it. */
export function nativeAgentChatPendingSettled(
	pending: NativeAgentChatPendingPrompt,
	snapshot: NativeAgentChatSnapshot | undefined,
): boolean {
	if (!snapshot) return false;
	if (
		pending.userEntriesAtSend !== null &&
		nativeTranscriptUserEntries(snapshot.transcript) > pending.userEntriesAtSend
	) {
		return true;
	}
	const before = pending.turnCompletedCountAtSend ?? "0";
	const after = snapshot.turnCompletedCount;
	return (
		isCanonicalDecimalString(after) &&
		isCanonicalDecimalString(before) &&
		compareDecimalStrings(after, before) > 0
	);
}

/** What a send that came back unconfirmed and has since been seen took
 * from the draft: the draft the composer kept for it goes, so one click
 * cannot queue it twice. A prompt the grace period released was not seen;
 * its draft stays. */
export function nativeAgentChatSeenUnconfirmed(
	pending: NativeAgentChatPendingPrompt | undefined,
	snapshot: NativeAgentChatSnapshot | undefined,
): AgentChatDraft | undefined {
	return pending?.unconfirmed &&
		!pending.released &&
		nativeAgentChatPendingSettled(pending, snapshot)
		? pending.draft
		: undefined;
}

/** The sent prompt while the newest read has not shown it yet. */
export function nativeAgentChatLivePending(
	pending: NativeAgentChatPendingPrompt | undefined,
	snapshot: NativeAgentChatSnapshot | undefined,
): NativeAgentChatPendingPrompt | undefined {
	return pending && !nativeAgentChatPendingSettled(pending, snapshot)
		? pending
		: undefined;
}

type NativeAgentChatComposerReason =
	| "sending"
	| "pending"
	| "queued"
	| "working"
	| "hostOutdated"
	| "unreported"
	| "attention"
	| "approval"
	| "unavailable";

export type NativeAgentChatComposerState =
	| { readonly kind: "ready" }
	| {
			readonly kind: "disabled";
			readonly reason: NativeAgentChatComposerReason;
	  };

/** Why a working turn keeps Send closed, by what the agent takes while it
 * works; `null` when its program's own word decides (`unreported`). */
const WORKING_TURN_REASON: Record<
	AgentInputWhileWorking,
	NativeAgentChatComposerReason | null
> = {
	idle_only: "working",
	host_predates: "hostOutdated",
	accepted: null,
};

/** What the composer makes of each display state: the provider's prompt,
 * which takes a message once nothing else holds it (an idle prompt, a
 * working turn, a turn that ended on a provider error), a wait for the
 * person that the Host shows, or no prompt to send to. */
const COMPOSER_BY_DISPLAY_STATE: Readonly<
	Record<AgentDisplayState, "prompt" | "attention" | "unavailable">
> = {
	waiting: "prompt",
	working: "prompt",
	error: "prompt",
	blocked: "attention",
	input: "attention",
	signedOut: "unavailable",
	connecting: "unavailable",
	unknown: "unavailable",
	exited: "unavailable",
};

/** Input is offered while the Host reports a prompt that takes it
 * (`hostPromptTakesMessage`): an idle prompt or one a failed turn left, or a
 * working turn the program itself reports as working when the provider's
 * prompt takes typed input during a turn and its Host negotiates that
 * (`agentInputWhileWorking`). The Host still decides admission; this only
 * explains why the composer is closed: an approval the chat shows is
 * answered there and any other wait for the person in the terminal; during
 * a turn it names what keeps the message out (the provider, a Host older
 * than the capability, or the program not saying it works); and one sent
 * prompt waits to be seen before the next. */
export function nativeAgentChatComposerState({
	runtime,
	state,
	sending,
	pending,
	inputWhileWorking = "idle_only",
	approvalShown = false,
}: {
	runtime:
		| Pick<HmuxAgentRuntimeState, "lifecycle" | "attention" | "programStatus">
		| undefined;
	state: AgentDisplayState;
	sending: boolean;
	/** The sent prompt the newest read has not shown yet. */
	pending:
		| Pick<NativeAgentChatPendingPrompt, "released" | "whileWorking">
		| undefined;
	inputWhileWorking?: AgentInputWhileWorking;
	approvalShown?: boolean;
}): NativeAgentChatComposerState {
	if (runtime?.lifecycle !== "running") {
		return { kind: "disabled", reason: "unavailable" };
	}
	if (sending) return { kind: "disabled", reason: "sending" };
	const shown = COMPOSER_BY_DISPLAY_STATE[state];
	if (
		shown === "attention" ||
		!hostPromptTakesMessage(runtime.attention, runtime.programStatus?.state)
	) {
		return {
			kind: "disabled",
			reason: approvalShown ? "approval" : "attention",
		};
	}
	// During a turn only the program's own word that it is working says its
	// prompt, and no dialog, takes the text; the Host refuses otherwise too.
	if (state === "working") {
		const reason =
			WORKING_TURN_REASON[inputWhileWorking] ??
			(runtime.programStatus?.state === "working" ? null : "unreported");
		if (reason) return { kind: "disabled", reason };
	}
	if (pending && !pending.released) {
		return {
			kind: "disabled",
			reason: nativeAgentChatPendingQueued(pending) ? "queued" : "pending",
		};
	}
	return shown === "prompt"
		? { kind: "ready" }
		: { kind: "disabled", reason: "unavailable" };
}

/** The Host reports an idle prompt that takes a message: the composer would
 * be ready with nothing sent or in flight, whatever the provider does with
 * input during a turn. */
export function nativeAgentChatIdle({
	runtime,
	state,
}: {
	runtime: Pick<HmuxAgentRuntimeState, "lifecycle" | "attention"> | undefined;
	state: AgentDisplayState;
}): boolean {
	return (
		nativeAgentChatComposerState({
			runtime,
			state,
			sending: false,
			pending: undefined,
		}).kind === "ready"
	);
}

/** What a closed composer says, and what it offers when one action opens
 * it: a Host older than the capability is rehosted on the current build.
 * A queued message says so itself, in the conversation. */
interface ComposerReasonPresentation {
	readonly remedy?: "rehost";
}

const COMPOSER_REASON: Record<
	NativeAgentChatComposerReason,
	(ComposerReasonPresentation & { readonly copy: string }) | null
> = {
	sending: { copy: "agents.nativeChat.reason.sending" },
	pending: { copy: "agents.nativeChat.reason.pending" },
	queued: null,
	working: { copy: "agents.nativeChat.reason.working" },
	hostOutdated: {
		copy: "agents.nativeChat.reason.hostOutdated",
		remedy: "rehost",
	},
	unreported: { copy: "agents.nativeChat.reason.unreported" },
	attention: { copy: "agents.nativeChat.reason.attention" },
	approval: { copy: "agents.nativeChat.reason.approval" },
	unavailable: { copy: "agents.nativeChat.reason.unavailable" },
};

export function nativeAgentChatComposerReason(
	state: NativeAgentChatComposerState,
): (ComposerReasonPresentation & { readonly text: string }) | null {
	const reason = state.kind === "ready" ? null : COMPOSER_REASON[state.reason];
	if (!reason) return null;
	const { copy, ...presentation } = reason;
	return { text: t(copy), ...presentation };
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
 * prompt the transcript already ends with (see `nativeAgentChatPendingEchoed`)
 * is shown once. A prompt queued while the agent worked
 * (`nativeAgentChatPendingQueued`) is a queued input instead, which the
 * timeline shows after the conversation (`splitWaitingInputs`), until the
 * transcript shows where the agent took it up. Tool calls read with the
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
	pending,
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
	pending?: NativeAgentChatPendingPrompt;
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
		const images = readHere
			? transcriptMessageImages(source, entry.attachments)
			: [];
		push({
			itemId: `native-entry:${index + 1}`,
			turnId,
			clientMessageId: turnId,
			body: {
				type: "message",
				role: entry.role,
				markdown: entry.text,
				...(images.length > 0 ? { images } : {}),
			},
			createdAtMs: 0,
		});
	});
	pushToolsThrough(entries.length);
	const unread =
		pending && !nativeAgentChatPendingEchoed(pending, transcript)
			? pending
			: undefined;
	if (unread && nativeAgentChatPendingQueued(unread)) {
		push({
			itemId: QUEUED_ITEM_ID,
			turnId,
			clientMessageId: turnId,
			body: { type: "queued_input", state: "queued", markdown: unread.text },
			createdAtMs: unread.sentAtMs,
		});
	}
	const pendingRow =
		unread && !nativeAgentChatPendingQueued(unread) ? unread : undefined;
	if (pendingRow) {
		openTurn(PENDING_ITEM_ID, pendingRow.sentAtMs);
		push({
			itemId: PENDING_ITEM_ID,
			turnId,
			clientMessageId: turnId,
			body: { type: "message", role: "user", markdown: pendingRow.text },
			createdAtMs: pendingRow.sentAtMs,
		});
	}
	if (!working && (!pendingRow || pendingRow.released)) closeTurn();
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

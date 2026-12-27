import type { ActionErrorPresentation } from "@/lib/agents/chat/actionErrorPresentation";
import {
	type BackendFailureContext,
	backendFailureCause,
	backendFailureOver,
	type OlderBackend,
} from "@/lib/agents/chat/backendFailure";
import { t } from "@/lib/i18n";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";

/** A refused or failed send: the typed token, the message the error carried
 * (already translated for refusals raised in the client), and when it
 * failed. */
export interface NativeAgentInputFailure {
	readonly code: string;
	readonly message?: string;
	readonly atMs: number;
}

export function nativeAgentInputFailure(
	cause: unknown,
	atMs: number = Date.now(),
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
	return message ? { code, message, atMs } : { code, atMs };
}

/** Failures after which the prompt may already be in the terminal: the
 * request was sent and its answer lost. */
const UNCONFIRMED_INPUT: ReadonlySet<string> = new Set([
	"agent_runtime_native_input_unconfirmed",
	"backend_request_deadline_exceeded",
	"backend_request_worker_failed",
	"backend_transport_eof",
	"backend_transport_timeout",
]);

/** Refusal tokens from `agent_runtime.native.input` and the Host prompt
 * admission, as their translated sentences. */
const INPUT_ERROR_COPY: Record<string, string> = {
	...Object.fromEntries(
		[...UNCONFIRMED_INPUT].map((code) => [
			code,
			"agents.nativeChat.error.unconfirmed",
		]),
	),
	agent_runtime_native_changed: "agents.nativeChat.error.changed",
	hmux_agent_prompt_runtime_changed: "agents.nativeChat.error.changed",
	// What the backend's second look after a Host refusal found: a question
	// or an approval of the agent's waits for the person, or neither.
	agent_runtime_native_attention_pending:
		"agents.nativeChat.error.attentionPending",
	agent_runtime_native_not_idle: "agents.nativeChat.error.notIdle",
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

/** Whether the agent's process runs and rests, as far as the Host can tell,
 * and its provider has reported nothing since it started. A refusal then may
 * not end by waiting: a sign-in or another startup question may be open that
 * nothing reports (#4104). */
export function nativeAgentUnreportedSinceStart({
	lifecycle,
	activity,
	source,
}: Pick<HmuxAgentRuntimeState, "lifecycle" | "activity" | "source">): boolean {
	return (
		lifecycle === "running" &&
		activity === "waiting" &&
		(source === "process_lifecycle" || source === "controller_input")
	);
}

/** Whether a failed send may still have reached the terminal: the composer
 * then holds it like a sent prompt, so the provider never queues it twice,
 * and keeps the draft in case it did not. */
export function nativeAgentInputMayHaveBeenWritten({
	code,
}: NativeAgentInputFailure): boolean {
	return UNCONFIRMED_INPUT.has(code);
}

/** A failed send as the composer shows it. */
interface NativeAgentInputNotice extends ActionErrorPresentation {
	readonly atMs: number;
	/** The backend kept it from being sent, so sending it again is the
	 * remedy. */
	readonly retry: boolean;
	/** The release this window can start in place of this computer's older
	 * backend (#1995). */
	readonly startCurrent?: string;
	/** What failed it is over: sending it again gets through. */
	readonly over?: true;
	/** The remedy is to write in the agent's terminal. */
	readonly inTerminal?: true;
}

const ACTIVATE_COMMAND = "dure backend activate";

/** A backend on an older release, and, unless a button starts the current one
 * instead, the command that does (#1724). */
function olderBackendSentence(
	older: OlderBackend | undefined,
	button: boolean,
): string {
	const sentence = older?.version
		? t("agents.nativeChat.error.backendOlder", {
				version: older.version,
				app: older.appVersion,
			})
		: t("agents.nativeChat.error.backendOlderRelease");
	return button
		? sentence
		: `${sentence} ${t("agents.nativeChat.error.backendOlderCommand", {
				command: ACTIVATE_COMMAND,
			})}`;
}

/** This app's own backend, or a newer one, runs now. */
export function currentBackendNotice(release: string): ActionErrorPresentation {
	return {
		message: t("agents.nativeChat.error.currentStarted", { app: release }),
	};
}

/** A catalogued token reads as its translated sentence, one the backend
 * explains as the backend's state, any other token as the message its error
 * carried, and a bare unknown token verbatim. The token stays as the
 * diagnostic detail whenever it is not already the message. `mayStart` says
 * that this window may start this computer's backend: a full one.
 * `unreported` is `nativeAgentUnreportedSinceStart` of the agent now. */
export function presentNativeAgentInputFailure(
	failure: NativeAgentInputFailure,
	{ older, current }: Pick<BackendFailureContext, "older" | "current"> = {},
	mayStart = false,
	unreported = false,
): NativeAgentInputNotice {
	const { code, message, atMs } = failure;
	const cause = backendFailureCause(code);
	if (cause === "busy") return { message: t("agents.chat.error.deadline"), detail: code, atMs, retry: true };
	// It was too old for the send, and a current one runs in its place now.
	if (cause === "older" && current)
		return { ...currentBackendNotice(current), atMs, retry: true, over: true };
	if (cause) {
		// Known to be older only where it is this computer's own.
		const startCurrent = mayStart ? older?.appVersion : undefined;
		return {
			message:
				cause === "older" || older
					? olderBackendSentence(older, startCurrent !== undefined)
					: t("agents.nativeChat.error.backendUnreachable"),
			detail: code,
			atMs,
			retry: true,
			...(startCurrent && { startCurrent }),
		};
	}
	if (unreported && code === "agent_runtime_native_not_idle") {
		return {
			message: t("agents.nativeChat.error.notReported"),
			detail: code,
			atMs,
			retry: false,
			inTerminal: true,
		};
	}
	const key = INPUT_ERROR_COPY[code];
	if (key) return { message: t(key), detail: code, atMs, retry: false };
	return message && message !== code
		? { message, detail: code, atMs, retry: false }
		: { message: code, atMs, retry: false };
}

/** A send the backend could not take is over once the backend answers again
 * (`backendFailureOver`); every other failure stands until the next send. */
export function nativeAgentInputFailureOver(
	{ code }: NativeAgentInputFailure,
	backend: BackendFailureContext,
): boolean {
	const cause = backendFailureCause(code);
	return cause !== undefined && backendFailureOver(cause, backend);
}

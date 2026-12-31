import { type DureBackendRouteAuthorityV1, sameDureBackendRouteAuthority } from "./dureBackendRoute";
import { rememberResumeAnswer } from "./dureResumeChoice";
import { t } from "@/lib/i18n";
import { REDUCE_CONTEXT } from "./dureAgentContext";
import { createDureAgentRuntimeClient } from "./dureAgentRuntime";
import {
	createDureBackendRequester,
	type DureBackendInvoke,
	dureBackendCapabilityMissing,
	DureBackendRequestError,
} from "./dureBackend";
import {
	isDureBackendProfileIdV1,
	isDureDomainIdV1,
} from "./dureProtocolIdentity";
import type { AgentApprovalChoice } from "@/lib/agents/approvalRequest";
import { isCanonicalDecimalString } from "@/lib/decimalString";

export interface NativeAgentPromptTargetV1 {
	readonly agentId: string;
	readonly backendProfileId: string;
	/** Terminal generation the pane presents; any other generation refuses. */
	readonly expectedTerminalEpoch: string;
}

export interface NativeAgentPromptReceiptV1 {
	readonly terminalEpoch: string;
	readonly recordId: string | null;
	/** The Host agent-state revision the prompt was admitted at, when the
	 * Host names it. */
	readonly admittedRevision?: string;
}

const MAX_PROMPT_BYTES = 64 * 1024;

function refused(code: string, message: string): DureBackendRequestError {
	return new DureBackendRequestError(code, t(message), {
		kind: "operation",
		disposition: "terminal",
	});
}

function record(value: unknown): Record<string, unknown> | undefined {
	return value !== null && typeof value === "object" && !Array.isArray(value)
		? (value as Record<string, unknown>)
		: undefined;
}

/** Sends one prompt through `agent_runtime.native.input`: the Host admits it
 * for the observed conversation at an idle prompt, or during a turn when the
 * provider's prompt takes typed input then, in one body+submit write. The exact selection revision is read fresh first, so a replaced
 * runtime or terminal generation refuses instead of typing into another one.
 * There is no retry: an uncertain PTY write must never be sent twice. */
export async function sendNativeAgentPrompt(
	target: NativeAgentPromptTargetV1,
	input: string | {
		readonly retryScheduleNoticeRevision: number;
		readonly selectionRevision: number;
		readonly routeAuthority: DureBackendRouteAuthorityV1;
	},
	options?: { invokeCommand?: DureBackendInvoke },
): Promise<NativeAgentPromptReceiptV1> {
	if (
		!isDureDomainIdV1(target.agentId) ||
		!isDureBackendProfileIdV1(target.backendProfileId) ||
		!target.expectedTerminalEpoch ||
		(typeof input === "string" &&
			(!input.trim() || input.includes("\0") || new TextEncoder().encode(input).length > MAX_PROMPT_BYTES))
	) {
		throw refused(
			"agent_runtime_native_request_invalid",
			"agents.nativeChat.error.requestInvalid",
		);
	}
	const projection = await createDureAgentRuntimeClient({
		profileId: target.backendProfileId,
		invokeCommand: options?.invokeCommand,
	}).inspect(target.agentId);
	if (
		projection.state !== "stable" ||
		projection.interactionProfile !== "native_cli" ||
		projection.stopFence.terminalEpoch !== target.expectedTerminalEpoch ||
		(typeof input !== "string" &&
			(!projection.scheduleNotice ||
				projection.scheduleNotice.revision !== input.retryScheduleNoticeRevision ||
				projection.selectionRevision !== input.selectionRevision ||
				!sameDureBackendRouteAuthority(projection.routeAuthority, input.routeAuthority)))
	) {
		throw refused(
			"agent_runtime_native_changed",
			"agents.nativeChat.error.changed",
		);
	}
	const request = createDureBackendRequester({
		profileId: target.backendProfileId,
		invokeCommand: options?.invokeCommand,
		invalidResponseCode: "agent_runtime_native_input_unconfirmed",
		invalidResponseMessage: "agents.nativeChat.error.unconfirmed",
		backendChangedCode: "agent_runtime_native_changed",
		backendChangedMessage: "agents.nativeChat.error.changed",
		requestFailedCode: "agent_runtime_native_input_failed",
		requestFailedMessage: "agents.nativeChat.error.refused",
	});
	const send = (content: Record<string, unknown>) =>
		request(
			"agent_runtime.native.input",
			{
				schemaVersion: 1,
				agentId: target.agentId,
				expectedSelectionRevision: projection.selectionRevision,
				expectedTerminalEpoch: target.expectedTerminalEpoch,
				...content,
			},
			{ kind: "exact", authority: projection.routeAuthority },
		);
	const response = await (typeof input === "string"
		? // Says that this app reads `kept_in_inbox`. A backend without
			// handovers refuses the field before anything is written.
			send({ text: input, keepDuringHandover: true }).catch((error) => {
				if (!dureBackendCapabilityMissing(error, REDUCE_CONTEXT)) throw error;
				return send({ text: input });
			})
		: send({ retryScheduleNoticeRevision: input.retryScheduleNoticeRevision }));
	const result = record(response.result);
	const receipt = record(result?.receipt);
	if (
		result?.schemaVersion !== 1 ||
		receipt?.terminalEpoch !== target.expectedTerminalEpoch ||
		(receipt.state !== "written_to_pty" && receipt.state !== "kept_in_inbox")
	) {
		throw refused(
			"agent_runtime_native_input_unconfirmed",
			"agents.nativeChat.error.unconfirmed",
		);
	}
	return {
		terminalEpoch: target.expectedTerminalEpoch,
		recordId: typeof receipt.recordId === "string" ? receipt.recordId : null,
		...(typeof receipt.admittedRevision === "string" &&
		isCanonicalDecimalString(receipt.admittedRevision)
			? { admittedRevision: receipt.admittedRevision }
			: {}),
	};
}

export interface NativeAgentAnswerReceiptV1 {
	readonly terminalEpoch: string;
	readonly attentionId: string;
}

const APPROVAL_CHOICES: ReadonlySet<string> = new Set([
	"approve",
	"approve_always",
	"deny",
]);

/** Answers the native agent's pending approval through
 * `agent_runtime.native.answer`: the Host writes the provider's keys only
 * while the approval `attentionId` names is pending and no one has typed
 * into the terminal since it was raised, so a stale card types nothing.
 * "Always allow" names the rule the card showed it saves (`alwaysRule`), and
 * is written only while the request still saves that one. */
export async function answerNativeAgentApproval(
	target: NativeAgentPromptTargetV1,
	attentionId: string,
	choice: AgentApprovalChoice,
	options?: { alwaysRule?: string; invokeCommand?: DureBackendInvoke },
): Promise<NativeAgentAnswerReceiptV1> {
	const alwaysRule = options?.alwaysRule;
	return sendNativeAgentAnswer(
		target,
		attentionId,
		"agent_runtime.native.answer",
		APPROVAL_CHOICES.has(choice) &&
			(choice === "approve_always") === Boolean(alwaysRule)
			? { choice, ...(alwaysRule ? { alwaysRule } : {}) }
			: undefined,
		options?.invokeCommand,
	);
}

/** Answers the native agent's pending question through
 * `agent_runtime.native.answer_question` by picking its option `option`, as
 * the card showed it under `question`: the Host writes that option's key
 * only while the question `attentionId` names is pending, its dialog stands
 * whole and untouched on the terminal, and no one has typed into the
 * terminal since it was raised. A backend that predates it refuses before
 * anything is sent. */
export async function answerNativeAgentQuestion(
	target: NativeAgentPromptTargetV1,
	attentionId: string,
	question: string,
	option: string,
	options?: { invokeCommand?: DureBackendInvoke; rememberResume?: boolean },
): Promise<NativeAgentAnswerReceiptV1> {
	const text = (value: string) =>
		value.trim() !== "" && new TextEncoder().encode(value).length <= 1024;
	return sendNativeAgentAnswer(
		target,
		attentionId,
		options?.rememberResume ? rememberResumeAnswer : "agent_runtime.native.answer_question",
		text(question) && text(option) ? { question, option } : undefined,
		options?.invokeCommand,
	);
}

/** The person's answer to one question of an ask. */
export interface NativeAgentQuestionAnswer {
	readonly question: string;
	readonly labels: readonly string[];
	readonly ownWords?: string;
}

/** Answers all questions the native agent asks at once through
 * `agent_runtime.native.answer_questions`, one entry per question: the Host
 * hands them to the agent as they are, and types nothing. It takes one set
 * per question, and only while it says that it takes them. A backend that
 * predates it refuses before anything is sent. */
export async function answerNativeAgentQuestions(
	target: NativeAgentPromptTargetV1,
	attentionId: string,
	answers: readonly NativeAgentQuestionAnswer[],
	options?: { invokeCommand?: DureBackendInvoke },
): Promise<NativeAgentAnswerReceiptV1> {
	return sendNativeAgentAnswer(
		target,
		attentionId,
		"agent_runtime.native.answer_questions",
		answers.length > 0 ? { answers } : undefined,
		options?.invokeCommand,
	);
}

/** Sends one answer to the attention `attentionId` names through
 * `operation`, with `answer`, the fields that say what it picks (none when
 * the caller found them malformed). The exact selection revision is read
 * fresh first, as for a prompt. There is no retry: an uncertain PTY write
 * must never be sent twice. */
async function sendNativeAgentAnswer(
	target: NativeAgentPromptTargetV1,
	attentionId: string,
	operation:
		| "agent_runtime.native.answer"
		| typeof rememberResumeAnswer
		| "agent_runtime.native.answer_question"
		| "agent_runtime.native.answer_questions",
	answer: Record<string, unknown> | undefined,
	invokeCommand: DureBackendInvoke | undefined,
): Promise<NativeAgentAnswerReceiptV1> {
	if (
		!isDureDomainIdV1(target.agentId) ||
		!isDureBackendProfileIdV1(target.backendProfileId) ||
		!target.expectedTerminalEpoch ||
		!attentionId ||
		(operation === rememberResumeAnswer && target.backendProfileId !== "local") ||
		!answer
	) {
		throw refused(
			"agent_runtime_native_request_invalid",
			"agents.nativeChat.error.requestInvalid",
		);
	}
	const projection = await createDureAgentRuntimeClient({
		profileId: target.backendProfileId,
		invokeCommand,
	}).inspect(target.agentId);
	if (
		projection.state !== "stable" ||
		projection.interactionProfile !== "native_cli" ||
		projection.stopFence.terminalEpoch !== target.expectedTerminalEpoch
	) {
		throw refused(
			"agent_runtime_native_changed",
			"agents.nativeChat.answer.error.changed",
		);
	}
	const body = {
		schemaVersion: 1,
		agentId: target.agentId,
		expectedSelectionRevision: projection.selectionRevision,
		expectedTerminalEpoch: target.expectedTerminalEpoch,
		attentionId,
		...answer,
	};
	const options = {
		invokeCommand,
		invalidResponseCode: "agent_runtime_native_answer_unconfirmed",
		invalidResponseMessage: "agents.nativeChat.answer.error.unconfirmed",
		backendChangedCode: "agent_runtime_native_changed",
		backendChangedMessage: "agents.nativeChat.answer.error.changed",
		requestFailedCode: "agent_runtime_native_answer_failed",
		requestFailedMessage: "agents.nativeChat.answer.error.failed",
	};
	const response = typeof operation === "function"
		? await operation(body, projection.routeAuthority, options)
		: await createDureBackendRequester({ profileId: target.backendProfileId, ...options })(
				operation, body, { kind: "exact", authority: projection.routeAuthority },
			);
	const result = record(response.result);
	const receipt = record(result?.receipt);
	if (
		result?.schemaVersion !== 1 ||
		receipt?.terminalEpoch !== target.expectedTerminalEpoch ||
		receipt.attentionId !== attentionId ||
		receipt.state !==
			(operation === "agent_runtime.native.answer_questions"
				? "handed_over"
				: "written_to_pty")
	) {
		throw refused(
			"agent_runtime_native_answer_unconfirmed",
			"agents.nativeChat.answer.error.unconfirmed",
		);
	}
	return { terminalEpoch: target.expectedTerminalEpoch, attentionId };
}

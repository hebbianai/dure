/**
 * The one way an answer to what an agent, a server key or a folder asks leaves
 * this phone: Allow, Deny, an option picked in a terminal agent's question, a
 * key's accept or decline, and whether a folder is trusted. Removing an agent,
 * which can't be taken back, leaves the same way. Each goes through an
 * `ApprovalGate`, which asks for the owner by the person's setting, or for a
 * key's accept and a folder's Trust every time. `undefined`: the sheet did not
 * pass, so nothing was sent.
 *
 * Only this module calls the commands that answer; `approvalAnswers.test.ts`
 * lists every way out and holds the rest of the app to it. Keys typed in a
 * terminal pass the same gate as its `guardInput`.
 */

import { type AgentRemoveOutcome, agentRemoveCommands } from "./agentRemoveWire";
import type { ApprovalGate } from "./approvalGate";
import { type AgentChatAction, type AgentChatActionAnswer, type AgentChatTarget, ipc } from "./ipc";
import { folderQuestionCommands, type HubFolderAnswerResult } from "./folderQuestionWire";
import { type HubKeyAnswerResult, keyAskCommands } from "./keyAskWire";

/** `send` once `gate` lets the answer to `approvalId` go. */
function past<T>(gate: ApprovalGate, approvalId: string, send: () => Promise<T>): Promise<T | undefined> {
	return new Promise((resolve, reject) => {
		gate.answer(approvalId, () => void send().then(resolve, reject), () => resolve(undefined));
	});
}

type ApprovalAnswerArgs = Parameters<typeof ipc.hubAgentApprovalAnswer>;
type QuestionAnswerArgs = Parameters<typeof ipc.hubAgentQuestionAnswer>;

/** Answers a terminal agent's approval. */
export function sendApprovalAnswer(
	gate: ApprovalGate,
	approvalId: string,
	...answer: ApprovalAnswerArgs
): Promise<Awaited<ReturnType<typeof ipc.hubAgentApprovalAnswer>> | undefined> {
	return past(gate, approvalId, () => ipc.hubAgentApprovalAnswer(...answer));
}

/**
 * The same from the chat of an attached session: past its attachment's gate,
 * which what is typed in the terminal passes too, or past home's while no
 * terminal is mounted. Home's gate serves every agent, and a Host counts its
 * attention ids from each terminal's start, so there the approval goes by its
 * full name, as on home's card (`needsYouKey`).
 */
export function sendAttachedApprovalAnswer(
	attached: ApprovalGate | undefined,
	home: () => ApprovalGate,
	...answer: ApprovalAnswerArgs
): ReturnType<typeof sendApprovalAnswer> {
	return pastAttached(attached, home, answer, () => ipc.hubAgentApprovalAnswer(...answer));
}

/** Picks an option of a terminal agent's question. */
export function sendQuestionAnswer(
	gate: ApprovalGate,
	questionId: string,
	...answer: QuestionAnswerArgs
): Promise<Awaited<ReturnType<typeof ipc.hubAgentQuestionAnswer>> | undefined> {
	return past(gate, questionId, () => ipc.hubAgentQuestionAnswer(...answer));
}

/** Picks an option of the attached agent's question, by the rule of its
 * approval's answer. */
export function sendAttachedQuestionAnswer(
	attached: ApprovalGate | undefined,
	home: () => ApprovalGate,
	...answer: QuestionAnswerArgs
): ReturnType<typeof sendQuestionAnswer> {
	return pastAttached(attached, home, answer, () => ipc.hubAgentQuestionAnswer(...answer));
}

function pastAttached<T>(
	attached: ApprovalGate | undefined,
	home: () => ApprovalGate,
	[hubId, { sessionId }, terminalEpoch, attentionId]: ApprovalAnswerArgs | QuestionAnswerArgs,
	send: () => Promise<T>,
): Promise<T | undefined> {
	return attached
		? past(attached, attentionId, send)
		: past(home(), JSON.stringify([hubId, sessionId, terminalEpoch, attentionId]), send);
}

/** Acts on a chat-owned agent. A message, a stop, and an answer to a question
 * or a sign-in allow nothing and go at once, as they do in a terminal. */
export function sendChatAction(
	gate: () => ApprovalGate,
	agent: { readonly hubId: string; readonly target: AgentChatTarget; readonly terminalEpoch: string },
	action: AgentChatAction,
): Promise<AgentChatActionAnswer | undefined> {
	const { hubId, target, terminalEpoch } = agent;
	const send = () => ipc.hubAgentChatAction(hubId, target, action);
	if (action.kind !== "answer" || action.answer.kind !== "permission") return send();
	return past(gate(), JSON.stringify([hubId, target.agentId, terminalEpoch, action.requestId]), send);
}

/** Accepts or declines a server key that waits on the person. */
export function sendKeyAnswer(
	gate: ApprovalGate,
	key: string,
	...answer: Parameters<typeof keyAskCommands.hubSshKeyAnswer>
): Promise<HubKeyAnswerResult | undefined> {
	return past(gate, key, () => keyAskCommands.hubSshKeyAnswer(...answer));
}

/** Trusts the folder an agent waits to start in, or ends that start. */
export function sendFolderAnswer(
	gate: ApprovalGate,
	key: string,
	...answer: Parameters<typeof folderQuestionCommands.hubFolderAnswer>
): Promise<HubFolderAnswerResult | undefined> {
	return past(gate, key, () => folderQuestionCommands.hubFolderAnswer(...answer));
}

/** Removes an agent on its computer. A retry of the press the owner already
 * passed for keeps its `actionId`, so it asks for nobody again. */
export function sendAgentRemoval(
	gate: ApprovalGate,
	...removal: Parameters<typeof agentRemoveCommands.hubRemoveAgent>
): Promise<AgentRemoveOutcome | undefined> {
	return past(gate, JSON.stringify(["remove", ...removal]), () => agentRemoveCommands.hubRemoveAgent(...removal));
}

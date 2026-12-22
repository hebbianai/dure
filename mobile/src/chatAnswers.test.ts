import { beforeEach, describe, expect, it, vi } from "vitest";

const native = vi.hoisted(() => ({ hubAgentApprovalAnswer: vi.fn(), hubAgentQuestionAnswer: vi.fn() }));
vi.mock("./ipc", () => ({ ipc: native }));

import type { AgentPromptAnswer } from "./agentPromptCommands";
import type { AgentRuntimeState } from "./agentRuntimeState";
import { createApprovalGate } from "./approvalGate";
import { createChatAnswers, hubChatAnswers } from "./chatAnswers";

const target = { boxId: "box", workspaceId: "space", sessionId: "session" };
const written: AgentPromptAnswer = { state: "written_to_pty" };

beforeEach(() => {
	native.hubAgentApprovalAnswer.mockReset().mockResolvedValue(written);
	native.hubAgentQuestionAnswer.mockReset().mockResolvedValue(written);
});

describe("the answers a computer takes from the chat (#2011)", () => {
	const gate = createApprovalGate({ enabled: () => false, confirm: vi.fn(), refused: vi.fn() });
	const offered = (session: Parameters<typeof hubChatAnswers>[0]) =>
		hubChatAnswers(session, "hub", target, () => undefined, () => gate);

	it("offers each only where the computer says it takes it", () => {
		expect(Object.keys(offered({}))).toEqual([]);
		expect(Object.keys(offered({ approval_answer: false, question_answer: false }))).toEqual([]);
		expect(Object.keys(offered({ approval_answer: true }))).toEqual(["answerApproval"]);
		expect(Object.keys(offered({ question_answer: true }))).toEqual(["answerQuestion"]);
	});

	it("sends each with the texts the card showed", async () => {
		const { answerApproval, answerQuestion } = offered({ approval_answer: true, question_answer: true });
		await expect(answerQuestion?.("attention-1", "Which database?", "SQLite", "epoch-1")).resolves.toEqual(written);
		expect(native.hubAgentQuestionAnswer.mock.calls).toEqual([
			["hub", target, "epoch-1", "attention-1", "Which database?", "SQLite"],
		]);
		await answerApproval?.("attention-2", "approve", "epoch-1", undefined);
		expect(native.hubAgentApprovalAnswer.mock.calls).toEqual([
			["hub", target, "epoch-1", "attention-2", "approve", undefined],
		]);
	});
});

it("keeps the newer answer when an earlier one is told late", async () => {
	const settle: ((answer: AgentPromptAnswer) => void)[] = [];
	const answers = createChatAnswers(
		{ answerQuestion: () => new Promise((resolve) => settle.push(resolve)) },
		() => "epoch-1",
		() => {},
	);
	const asks = (attentionId: string) =>
		answers.question({
			lifecycle: "running",
			activity: "waiting",
			attention: "input_required",
			revision: "1",
			turnCompletedCount: "0",
			attentionId,
			questionRequest: { questions: [{ question: "Which?", options: [{ label: "A" }] }], dialogName: "answer: Which?" },
		} as AgentRuntimeState);
	asks("attention-1").answering?.pick("Which?", "A");
	asks("attention-2").answering?.pick("Which?", "A");
	settle[0]({ state: "refused", code: "attention_changed" });
	await Promise.resolve();
	await Promise.resolve();
	expect(asks("attention-2").answering).toMatchObject({ sending: true });
	settle[1](written);
	await vi.waitFor(() => expect(asks("attention-2")).toEqual({ answered: true }));
});

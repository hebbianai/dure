import { describe, expect, it } from "vitest";
import { parsePendingQuestions } from "@/lib/agents/chat/agentPendingPresentation";
import {
	nativeAgentQuestionCardRequest,
	nativeAgentQuestionOption,
	presentNativeAgentAnswerError,
} from "@/lib/agents/chat/nativeAgentPendingRequest";
import type { AgentQuestion } from "@/lib/agents/questionRequest";

const database: AgentQuestion = {
	header: "Database",
	question: "Which database?",
	options: [{ label: "SQLite", description: "One file" }, { label: "Postgres" }],
	otherAnswer: true,
};
const place = { agentId: "agent-1", terminalEpoch: "terminal-1" };

describe("native agent question cards", () => {
	it("shows the Host's question as every question card reads one", () => {
		const card = nativeAgentQuestionCardRequest(
			{
				attentionId: "attention-4",
				request: {
					questions: [
						{
							header: "Database",
							question: "Which database?",
							options: [{ label: "SQLite", description: "One file" }, { label: "Postgres" }],
							otherAnswer: true,
						},
						{
							question: "Which checks?",
							options: [{ label: "Lint" }],
							multiSelect: true,
						},
					],
				},
			},
			{ agentId: "agent-1", terminalEpoch: "terminal-1" },
		);
		expect(card).toMatchObject({
			interactionSessionId: "native:agent-1",
			runtime: { runtimeGeneration: "terminal-1" },
			request: { requestId: "attention-4", kind: "question" },
		});
		expect(parsePendingQuestions(card.request.payload)).toEqual([
			{
				id: "Which database?",
				header: "Database",
				question: "Which database?",
				options: [{ label: "SQLite", description: "One file" }, { label: "Postgres" }],
				multiSelect: false,
				allowOther: true,
				isSecret: false,
			},
			{
				id: "Which checks?",
				question: "Which checks?",
				options: [{ label: "Lint" }],
				multiSelect: true,
				allowOther: false,
				isSecret: false,
			},
		]);
	});

	it("offers the options alone of a question it answers", () => {
		const card = nativeAgentQuestionCardRequest(
			{
				attentionId: "attention-4",
				request: { questions: [database], dialogName: "answer: Which database?" },
			},
			place,
		);
		expect(parsePendingQuestions(card.request.payload)?.[0]).toMatchObject({
			options: database.options,
			allowOther: false,
		});
	});

	it("reads the option a card's answer picks, and nothing else", () => {
		const pick = (answer: unknown) => nativeAgentQuestionOption(database, answer);
		expect(pick({ answers: { "Which database?": "Postgres" } })).toBe("Postgres");
		for (const answer of [
			undefined,
			{ decision: "deny" },
			{ answers: { "Which database?": "MySQL" } },
			{ answers: { "Which database?": "SQLite, Postgres" } },
			{ answers: { "Which cache?": "SQLite" } },
			{ answers: "SQLite" },
		]) {
			expect(pick(answer), JSON.stringify(answer)).toBeUndefined();
		}
	});

	it("names a stale or undeliverable answer and keeps its token", () => {
		const changed = presentNativeAgentAnswerError({
			code: "agent_runtime_native_answer_changed",
			atMs: 1_000,
		});
		expect(changed.detail).toBe("agent_runtime_native_answer_changed");
		expect(changed.atMs).toBe(1_000);
		expect(changed.message).not.toBe(changed.detail);
		const unknown = presentNativeAgentAnswerError({
			code: "something_else",
			atMs: 1_000,
		});
		expect(unknown.message).not.toBe("something_else");
	});
});

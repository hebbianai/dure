import { describe, expect, it } from "vitest";
import { parsePendingQuestions } from "@/lib/agents/chat/agentPendingPresentation";
import { nativeAgentQuestionCardRequest } from "@/lib/agents/chat/nativeAgentPendingRequest";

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
});

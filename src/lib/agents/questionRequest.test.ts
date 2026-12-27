import { describe, expect, it } from "vitest";
import {
	type AgentQuestionRequest,
	answerableQuestion,
	parseAgentQuestionRequest,
	pendingQuestion,
} from "@/lib/agents/questionRequest";

const database = {
	header: "Database",
	question: "Which database should the service use?",
	options: [
		{ label: "PostgreSQL", description: "Relational, with the team's tooling" },
		{ label: "SQLite" },
	],
	otherAnswer: true,
} as const;

const request: AgentQuestionRequest = { questions: [database] };

describe("parseAgentQuestionRequest", () => {
	it("reads each question, its header and the options it offers", () => {
		const checks = {
			question: "Which checks\nshould run?",
			options: [{ label: "Lint" }, { label: "Tests" }],
			multiSelect: true,
		} as const;
		expect(parseAgentQuestionRequest({ questions: [database, checks] })).toEqual({
			questions: [database, checks],
		});
		// What a newer Host may add, or leave empty, says nothing more.
		expect(
			parseAgentQuestionRequest({
				questions: [{ ...database, header: "", later: 1, multiSelect: false }],
				later: 1,
			}),
		).toEqual({
			questions: [
				{
					question: database.question,
					options: database.options,
					otherAnswer: true,
				},
			],
		});
	});

	it("leaves out the formatting characters a text could hide behind", () => {
		const asked = parseAgentQuestionRequest({
			questions: [
				{
					question: "Which‮ one?",
					options: [{ label: "A​B", description: "⁦x" }],
				},
			],
		});
		expect(asked?.questions[0]).toEqual({
			question: "Which one?",
			options: [{ label: "AB", description: "x" }],
		});
	});

	it("keeps each text as the Host holds it where the Host takes answers that name it", () => {
		const asked = {
			questions: [
				{
					question: "Which\u200d one?",
					options: [{ label: "👩\u200d💻" }, { label: "Plain, too" }],
				},
			],
		};
		expect(
			parseAgentQuestionRequest({ ...asked, takesAnswers: true }),
		).toEqual({
			takesAnswers: true,
			questions: [
				{
					question: "Which one?",
					exactQuestion: "Which\u200d one?",
					options: [
						{ label: "👩💻", exactLabel: "👩\u200d💻" },
						{ label: "Plain, too" },
					],
				},
			],
		});
		for (const takesAnswers of [undefined, false, "true"]) {
			expect(
				parseAgentQuestionRequest({ ...asked, takesAnswers }),
			).not.toHaveProperty("takesAnswers");
		}
	});

	it("is absent when anything it asks is malformed or out of bounds", () => {
		const question = (change: Record<string, unknown>) => ({
			questions: [{ ...database, ...change }],
		});
		for (const value of [
			undefined,
			null,
			"Which?",
			{},
			{ questions: [] },
			{ questions: "Which?" },
			{ questions: [database, database] },
			{ questions: Array.from({ length: 5 }, (_, n) => ({ ...database, question: `${n}?` })) },
			question({ question: "" }),
			question({ question: "  " }),
			question({ question: "​" }),
			question({ question: "Which\r?" }),
			question({ question: "x".repeat(1025) }),
			question({ header: "Data\nbase" }),
			question({ header: 7 }),
			question({ options: "SQLite" }),
			question({ options: [{ label: "A" }, { label: "A" }] }),
			question({ options: [{ label: "Tab\there" }] }),
			question({ options: [{ label: "" }] }),
			question({ options: [{ label: "A", description: 7 }] }),
			question({ options: [], otherAnswer: false }),
			question({
				options: Array.from({ length: 9 }, (_, n) => ({ label: `${n}` })),
			}),
			question({
				options: Array.from({ length: 8 }, (_, n) => ({
					label: `${n}`,
					description: "d".repeat(1024),
				})),
			}),
		]) {
			expect(parseAgentQuestionRequest(value)).toBeUndefined();
		}
		// A question the person answers in their own words alone.
		expect(
			parseAgentQuestionRequest(question({ options: [] }))?.questions[0].options,
		).toEqual([]);
	});
});

const NAME = "answer: Which database should the service use? (PostgreSQL · SQLite)";

describe("answerableQuestion", () => {
	it("is the one question that takes one option while the Host names its dialog", () => {
		const named = parseAgentQuestionRequest({ questions: [database], dialogName: NAME });
		expect(named).toEqual({ questions: [database], dialogName: NAME });
		expect(named && answerableQuestion(named)).toEqual(database);
		// A dialog's name may be longer than any one of its texts.
		const long = `answer: ${"x".repeat(2040)}`;
		expect(
			parseAgentQuestionRequest({ questions: [database], dialogName: long })
				?.dialogName,
		).toBe(long);
	});

	it("is none without that name, or for anything but one plain choice", () => {
		const checks = { question: "Which checks?", options: [{ label: "Lint" }] };
		for (const value of [
			{ questions: [database] },
			{ questions: [database], dialogName: "" },
			{ questions: [database], dialogName: 7 },
			{ questions: [database], dialogName: "answer:\nWhich?" },
			{ questions: [database], dialogName: "answer\u202e: Which?" },
			{ questions: [database], dialogName: "x".repeat(2049) },
			{ questions: [{ ...database, multiSelect: true }], dialogName: NAME },
			{ questions: [database, checks], dialogName: NAME },
			{ questions: [{ ...database, options: [] }], dialogName: NAME },
		]) {
			const asked = parseAgentQuestionRequest(value);
			expect(asked, JSON.stringify(value)).toBeDefined();
			expect(asked && answerableQuestion(asked), JSON.stringify(value)).toBeUndefined();
		}
	});
});

describe("pendingQuestion", () => {
	const asking = {
		lifecycle: "running",
		attention: "input_required",
		attentionId: "attention-4",
		questionRequest: request,
	};

	it("is the question the agent waits on while the Host shows what it asks", () => {
		expect(pendingQuestion(asking)).toEqual({
			attentionId: "attention-4",
			request,
		});
	});

	it("is none for any other wait, or a question the Host says nothing of", () => {
		for (const runtime of [
			undefined,
			{ ...asking, questionRequest: undefined },
			{ ...asking, attention: "approval_required" },
			{ ...asking, lifecycle: "exited" },
			{ ...asking, attentionId: undefined },
		]) {
			expect(pendingQuestion(runtime)).toBeUndefined();
		}
	});
});

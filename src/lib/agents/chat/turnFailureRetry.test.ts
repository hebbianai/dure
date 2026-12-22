import { describe, expect, it } from "vitest";
import type { AgentChatTurnBlock } from "@/lib/agents/chat/agentChatProjection";
import type { AgentChatSettledSnapshot } from "@/lib/agents/chat/agentChatSessionView";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";
import { presentTurnFailure } from "@/lib/agents/chat/turnFailureReason";
import {
	canSessionRetryFailedTurn,
	turnRetryInput,
} from "@/lib/agents/chat/turnFailureRetry";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";

function row(
	sequence: number,
	body: AgentTimelineRowV1["item"]["body"],
): AgentTimelineRowV1 {
	return {
		cursor: { epoch: "timeline-1", sequence },
		item: {
			itemId: `item-${sequence}`,
			turnId: "turn-1",
			clientMessageId: "message-1",
			providerMessageId: null,
			createdAtMs: sequence,
			body,
		},
	};
}

function failedTurn(
	overrides: Partial<AgentChatTurnBlock> = {},
): AgentChatTurnBlock {
	return {
		kind: "turn",
		key: "turn-1",
		turnId: "turn-1",
		clientMessageId: "message-1",
		state: "failed",
		failure: {
			itemId: "item-failed",
			...presentTurnFailure("provider_error", {
				error: "server_error",
				status: 529,
				words: "API Error: 529 Overloaded.",
				requiredRuntimeVersion: null,
			}),
		},
		rows: [
			{
				key: "timeline:timeline-1:1",
				revision: "timeline-1:1",
				timeline: row(1, {
					type: "message",
					role: "user",
					markdown: "finish the report",
				}),
			},
		],
		assistantMarkdown: "",
		workedMs: null,
		...overrides,
	};
}

describe("turnRetryInput", () => {
	it("returns the stored prompt for a transient failure with no provider progress", () => {
		expect(
			turnRetryInput(failedTurn(), {
				itemId: "item-failed",
				userInput: "finish the report",
			}),
		).toBe("finish the report");
	});

	it("returns null for non-transient failures or missing/blank user input", () => {
		expect(
			turnRetryInput(
				failedTurn({
					failure: {
						itemId: "item-failed",
						...presentTurnFailure("usage_limit"),
					},
				}),
				{ itemId: "item-failed", userInput: "finish the report" },
			),
		).toBeNull();
		expect(
			turnRetryInput(failedTurn(), { itemId: "item-failed", userInput: null }),
		).toBeNull();
		expect(
			turnRetryInput(failedTurn(), { itemId: "item-failed", userInput: "   " }),
		).toBeNull();
		expect(
			turnRetryInput(failedTurn(), {
				itemId: "item-other",
				userInput: "finish the report",
			}),
		).toBeNull();
	});

	it("refuses to retry when the provider already produced output, reasoning, plan, or tool work", () => {
		const progressBodies: AgentTimelineRowV1["item"]["body"][] = [
			{ type: "message", role: "assistant", markdown: "Working on it" },
			{ type: "reasoning", text: "Let me inspect the repo" },
			{
				type: "tool",
				toolCallId: "tool-1",
				name: "bash",
				state: "completed",
				input: null,
				output: "ok",
			},
			{ type: "tool_input", jsonText: "{}" },
			{ type: "plan", value: { steps: [] } },
			{
				type: "pending_answer",
				idempotencyKey: "req-1",
				request: {
					interactionSessionId: "interaction-1",
					request: {
						requestId: "req-1",
						kind: "permission",
						turnId: "turn-1",
						clientMessageId: "message-1",
						payload: {},
						createdAtMs: 2,
					},
					runtime: {
						runtimeGeneration: "runtime-1",
						providerEpoch: "query-1",
					},
				},
				answer: "approve",
			},
		];
		for (const body of progressBodies) {
			const turn = failedTurn({
				rows: [
					...failedTurn().rows,
					{
						key: "timeline:timeline-1:2",
						revision: "timeline-1:2",
						timeline: row(2, body),
					},
				],
			});
			expect(
				turnRetryInput(turn, {
					itemId: "item-failed",
					userInput: "finish the report",
				}),
			).toBeNull();
		}
		expect(
			turnRetryInput(failedTurn({ assistantMarkdown: "Partial answer" }), {
				itemId: "item-failed",
				userInput: "finish the report",
			}),
		).toBeNull();
	});
});

describe("canSessionRetryFailedTurn", () => {
	function readySession(
		patch: Partial<AgentChatSettledSnapshot> = {},
	): AgentChatSettledSnapshot {
		return {
			...chatComposerSessionFixture("claude"),
			...patch,
		};
	}

	it("allows one retry when the session is ready, idle, and unlocked", () => {
		expect(canSessionRetryFailedTurn(readySession(), "item-failed")).toBe(true);
	});

	it("blocks retry when already retried, busy, queued, locked, reconnecting, or exited", () => {
		expect(
			canSessionRetryFailedTurn(readySession(), "item-failed", {
				retriedFailureItemIds: new Set(["item-failed"]),
			}),
		).toBe(false);
		expect(
			canSessionRetryFailedTurn(readySession(), "item-failed", {
				disabled: true,
			}),
		).toBe(false);
		expect(
			canSessionRetryFailedTurn(
				readySession({ sending: true }),
				"item-failed",
			),
		).toBe(false);
		expect(
			canSessionRetryFailedTurn(
				readySession({ retryTurnAvailable: true }),
				"item-failed",
			),
		).toBe(false);
		expect(
			canSessionRetryFailedTurn(
				readySession({ reconnecting: true }),
				"item-failed",
			),
		).toBe(false);
		expect(
			canSessionRetryFailedTurn(
				readySession({
					activeTurn: { turnId: "t-2", clientMessageId: "m-2" },
				}),
				"item-failed",
			),
		).toBe(false);
		expect(
			canSessionRetryFailedTurn(
				readySession({
					queuedMessages: [
						{
							clientMessageId: "q-1",
							preview: "queued",
							sequence: 1,
						},
					],
				}),
				"item-failed",
			),
		).toBe(false);
		const exited = readySession();
		exited.page = {
			...exited.page!,
			rows: [
				row(1, {
					type: "lifecycle",
					state: "session_exited",
					detail: "exit_code:1",
				}),
			],
		};
		expect(canSessionRetryFailedTurn(exited, "item-failed")).toBe(false);
	});
});

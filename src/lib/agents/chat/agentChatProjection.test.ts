import { describe, expect, it, vi } from "vitest";
import {
	activeAgentChatTurn,
	convergeAgentChatDelta,
	convergeAgentChatHistory,
	convergeAgentChatPage,
	projectAgentChatTranscript,
	segmentAgentChatRows,
	splitWaitingInputs,
	transcriptTailFacts,
} from "@/lib/agents/chat/agentChatProjection";
import {
	type AgentTimelinePageV1,
	parseAgentTimelineReadV1,
} from "@/lib/agents/chat/agentConversationContract";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";
import { observedConversationActivity } from "@/lib/agents/chat/observedRuntimeFacts";
import { DELIVERY_UNCONFIRMED_WORDS } from "@/lib/agents/chat/unconfirmedDelivery";
import resendVectors from "../../../../crates/dure-app/testdata/failed-turn-resend-v1.json";

function page(sequence = 1): AgentTimelinePageV1 {
	return {
		binding: {
			schemaVersion: 1,
			interactionSessionId: "interaction-1",
			agentId: "agent-1",
			providerId: "claude",
			executionProfile: { kind: "provider_default" },
			providerConversationRef: null,
			runtime: {
				runtimeGeneration: "runtime-1",
				providerEpoch: "query-1",
			},
			timelineEpoch: "timeline-1",
			bindingRevision: 1,
			historyComplete: true,
			createdAtMs: 1,
			updatedAtMs: 1,
		},
		rows: [],
		liveText: [],
		pendingRequests: [],
		activeTurn: null,
		recovery: null,
		latestFailure: null,
		goal: null,
		finalCursor: { epoch: "timeline-1", sequence },
		hasMore: false,
	};
}

function row(sequence: number): AgentTimelinePageV1["rows"][number] {
	return {
		cursor: { epoch: "timeline-1", sequence },
		item: {
			itemId: `item-${sequence}`,
			turnId: null,
			clientMessageId: null,
			providerMessageId: `provider-message-${sequence}`,
			body: { type: "message", role: "assistant", markdown: `${sequence}` },
			createdAtMs: sequence,
		},
	};
}

describe("agent chat projection", () => {
	it("replaces the failure snapshot on deltas without deriving it from retained rows", () => {
		const current = page(1);
		current.rows = [row(1)];
		const next = page(2);
		next.rows = [row(2)];
		next.latestFailure = {
			itemId: "failed",
			createdAtMs: 2,
			reason: "usage_limit",
			userInput: "original",
		};
		const identity = {
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
		};
		const failed = convergeAgentChatDelta(current, next, identity, 1);
		expect(failed.rows).toHaveLength(1);
		expect(failed.latestFailure?.userInput).toBe("original");
		const continued = page(3);
		continued.rows = [row(3)];
		expect(
			convergeAgentChatDelta(failed, continued, identity).latestFailure,
		).toBeNull();
	});

	it("keeps the objects a read only says again", () => {
		const identity = { agentId: "agent-1", interactionSessionId: "interaction-1" };
		const head = (text: string) => ({
			streamId: "stream-1",
			itemId: "live-1",
			kind: "assistant" as const,
			text,
			turnId: "turn-1",
			clientMessageId: "message-1",
			providerMessageId: "provider-1",
			updatedAtMs: 1,
		});
		const turn = () => ({ turnId: "turn-1", clientMessageId: "message-1" });
		const current = { ...page(), activeTurn: turn(), liveText: [head("a")] };
		const grown = convergeAgentChatDelta(
			current,
			{ ...page(), activeTurn: turn(), liveText: [head("a b")] },
			identity,
		);
		const { liveText, ...rest } = grown;
		expect(liveText[0]?.text).toBe("a b");
		for (const [key, value] of Object.entries(rest)) {
			expect(value, key).toBe(current[key as keyof typeof rest]);
		}
		const ended = convergeAgentChatDelta(grown, page(), identity);
		expect(ended.activeTurn).toBeNull();
		expect(ended.liveText).toEqual([]);
		expect(ended.binding).toBe(current.binding);
	});

	it("keeps how many private details were left out of a message across reads that do not repeat it", () => {
		const identity = { agentId: "agent-1", interactionSessionId: "interaction-1" };
		const requested = { ...page(2), rows: [row(2)], hasMore: true, privateDetailsOmitted: { second: 2 } };
		const quiet = convergeAgentChatDelta(requested, page(2), identity);
		expect(quiet.privateDetailsOmitted).toBe(requested.privateDetailsOmitted);
		const older = { ...page(1), rows: [row(1)], privateDetailsOmitted: { first: 1 } };
		const both = convergeAgentChatHistory(quiet, requested, older, identity);
		expect(both.privateDetailsOmitted).toEqual({ first: 1, second: 2 });
		const again = convergeAgentChatDelta(
			both,
			{ ...page(3), rows: [row(3)], privateDetailsOmitted: { second: 3, third: 1 } },
			identity,
		);
		expect(again.privateDetailsOmitted).toEqual({ first: 1, second: 3, third: 1 });
	});

	it("ignores an older complete snapshot and accepts a runtime replacement", () => {
		const current = page(4);
		expect(
			convergeAgentChatPage(current, page(3), {
				agentId: "agent-1",
				interactionSessionId: "interaction-1",
			}),
		).toBe(current);

		const replacement = page(4);
		replacement.binding.bindingRevision = 2;
		replacement.binding.runtime = {
			runtimeGeneration: "runtime-2",
			providerEpoch: "query-2",
		};
		expect(
			convergeAgentChatPage(current, replacement, {
				agentId: "agent-1",
				interactionSessionId: "interaction-1",
			}),
		).toBe(replacement);
	});

	it("converges cursor deltas without replacing the retained tail", () => {
		const current = page(2);
		current.rows = [row(1), row(2)];
		current.hasMore = true;
		const liveOnly = page(2);
		liveOnly.liveText = [
			{
				streamId: "stream-1",
				itemId: "live-1",
				kind: "assistant",
				text: "streaming",
				turnId: null,
				clientMessageId: null,
				providerMessageId: "provider-message-live",
				updatedAtMs: 3,
			},
		];

		const live = convergeAgentChatDelta(
			current,
			liveOnly,
			{ agentId: "agent-1", interactionSessionId: "interaction-1" },
			3,
		);
		expect(live.rows).toBe(current.rows);
		expect(live.liveText).toBe(liveOnly.liveText);
		expect(live.hasMore).toBe(true);

		const appended = page(4);
		appended.rows = [row(3), row(4)];
		const next = convergeAgentChatDelta(
			live,
			appended,
			{ agentId: "agent-1", interactionSessionId: "interaction-1" },
			3,
		);
		expect(next.rows.map((entry) => entry.cursor.sequence)).toEqual([2, 3, 4]);
		expect(next.finalCursor.sequence).toBe(4);
		expect(next.hasMore).toBe(true);
	});

	it("prepends canonical history while preserving the live head cursor", () => {
		const requested = page(6);
		requested.rows = [row(5), row(6)];
		requested.hasMore = true;
		const current = {
			...requested,
			rows: [row(6)],
			liveText: [
				{
					streamId: "stream-live",
					itemId: "item-live",
					kind: "assistant" as const,
					text: "new live head",
					turnId: null,
					clientMessageId: null,
					providerMessageId: "provider-live",
					updatedAtMs: 7,
				},
			],
		};
		const older = page(3);
		older.rows = [row(3), row(4)];
		older.hasMore = false;

		const merged = convergeAgentChatHistory(current, requested, older, {
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
		});

		expect(merged.rows.map((entry) => entry.cursor.sequence)).toEqual([
			3, 4, 5, 6,
		]);
		expect(merged.finalCursor.sequence).toBe(6);
		expect(merged.liveText).toBe(current.liveText);
		expect(merged.hasMore).toBe(false);
	});

	it("merges shared retained rows without serializing their payloads", () => {
		const requested = page(2049);
		requested.rows = Array.from({ length: 2048 }, (_, index) => {
			const retained = row(index + 2);
			retained.item.body = {
				type: "message",
				role: "assistant",
				markdown: "x".repeat(8192),
			};
			return retained;
		});
		const current = { ...requested, rows: [...requested.rows] };
		const older = page(1);
		older.rows = [row(1)];
		const stringify = vi.spyOn(JSON, "stringify");
		let merged: AgentTimelinePageV1;
		let serializationCount: number;
		try {
			merged = convergeAgentChatHistory(current, requested, older, {
				agentId: "agent-1",
				interactionSessionId: "interaction-1",
			});
			serializationCount = stringify.mock.calls.length;
		} finally {
			stringify.mockRestore();
		}

		expect(serializationCount).toBe(0);
		expect(merged.rows).toHaveLength(2049);
		expect(merged.rows[0]).toBe(older.rows[0]);
		expect(
			merged.rows
				.slice(1)
				.every((entry, index) => entry === current.rows[index]),
		).toBe(true);
	});

	it("takes a running call whose input was cleared between two reads as the same row", () => {
		const running = (command: string | null): AgentTimelineRowV1 => ({
			...row(4),
			item: {
				...row(4).item,
				body: {
					type: "tool",
					toolCallId: "call-1",
					name: "Bash",
					state: "running",
					input: command === null ? null : { command },
					output: null,
				},
			},
		});
		const older = page(2);
		older.rows = [row(1), row(2)];
		older.finalCursor.sequence = 1;
		const merge = (before: AgentTimelineRowV1, now: AgentTimelineRowV1) => {
			const requested = { ...page(4), rows: [row(3), before], hasMore: true };
			return convergeAgentChatHistory({ ...requested, rows: [now] }, requested, older, {
				agentId: "agent-1",
				interactionSessionId: "interaction-1",
			}).rows[3];
		};

		expect(merge(running("ls"), running(null))).toEqual(running("ls"));
		expect(merge(running(null), running("ls"))).toEqual(running("ls"));
		expect(() => merge(running("ls"), running("pwd"))).toThrow("agent_chat_history_row_conflict");
	});

	it("rejects conflicting overlap while deduplicating an exact retained row", () => {
		const requested = page(4);
		requested.rows = [row(3), row(4)];
		requested.hasMore = true;
		const older = page(2);
		older.rows = [row(1), row(2)];
		older.finalCursor.sequence = 1;
		const current = { ...requested, rows: [row(4)] };
		expect(
			convergeAgentChatHistory(current, requested, older, {
				agentId: "agent-1",
				interactionSessionId: "interaction-1",
			}).rows.map((entry) => entry.cursor.sequence),
		).toEqual([1, 2, 3, 4]);

		const conflicting = { ...current, rows: [row(4)] };
		conflicting.rows[0]!.item.itemId = "conflicting-item";
		expect(() =>
			convergeAgentChatHistory(conflicting, requested, older, {
				agentId: "agent-1",
				interactionSessionId: "interaction-1",
			}),
		).toThrow("agent_chat_history_row_conflict");

		conflicting.rows[0]!.item = {
			...row(4).item,
			body: { type: "message", role: "assistant", markdown: "changed content" },
		};
		expect(() =>
			convergeAgentChatHistory(conflicting, requested, older, {
				agentId: "agent-1",
				interactionSessionId: "interaction-1",
			}),
		).toThrow("agent_chat_history_row_conflict");

		const wrongCredential = {
			...older,
			binding: {
				...older.binding,
				executionProfile: {
					kind: "credential_reference" as const,
					reference_id: "other-account",
					credential_generation: "credential-2",
				},
			},
		};
		expect(() =>
			convergeAgentChatHistory(current, requested, wrongCredential, {
				agentId: "agent-1",
				interactionSessionId: "interaction-1",
			}),
		).toThrow("agent_chat_runtime_fence_conflict");
	});

	it("rejects a cursor delta that crosses authority or cannot advance", () => {
		const current = page(2);
		const replacement = page(3);
		replacement.rows = [row(3)];
		replacement.binding.runtime.runtimeGeneration = "runtime-2";
		expect(() =>
			convergeAgentChatDelta(
				current,
				replacement,
				{ agentId: "agent-1", interactionSessionId: "interaction-1" },
				128,
			),
		).toThrow("agent_chat_runtime_fence_conflict");

		const stalled = page(2);
		stalled.hasMore = true;
		expect(() =>
			convergeAgentChatDelta(
				current,
				stalled,
				{ agentId: "agent-1", interactionSessionId: "interaction-1" },
				128,
			),
		).toThrow("agent_chat_delta_cursor_invalid");
	});

	it("uses the authoritative active-turn snapshot as the interrupt fence", () => {
		const active = page(3);
		active.activeTurn = {
			turnId: "turn-1",
			clientMessageId: "message-1",
		};
		active.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: "item-1",
					turnId: "turn-1",
					clientMessageId: "message-1",
					providerMessageId: null,
					body: { type: "lifecycle", state: "turn_started", detail: null },
					createdAtMs: 1,
				},
			},
		];
		expect(activeAgentChatTurn(active)).toEqual({
			turnId: "turn-1",
			clientMessageId: "message-1",
		});
		active.rows.push({
			cursor: { epoch: "timeline-1", sequence: 2 },
			item: {
				itemId: "item-2",
				turnId: null,
				clientMessageId: "message-other",
				providerMessageId: null,
				body: { type: "lifecycle", state: "turn_failed", detail: null },
				createdAtMs: 2,
			},
		});
		expect(activeAgentChatTurn(active)).toEqual({
			turnId: "turn-1",
			clientMessageId: "message-1",
		});
		active.rows.push({
			cursor: { epoch: "timeline-1", sequence: 3 },
			item: {
				itemId: "item-3",
				turnId: null,
				clientMessageId: "message-1",
				providerMessageId: null,
				body: { type: "lifecycle", state: "turn_completed", detail: null },
				createdAtMs: 3,
			},
		});
		active.activeTurn = null;
		expect(activeAgentChatTurn(active)).toBeUndefined();
	});

	it("keeps the active turn authority when a bounded delta trims its start row", () => {
		const current = page(1);
		current.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: "turn-start",
					turnId: "turn-1",
					clientMessageId: "message-1",
					providerMessageId: null,
					body: { type: "lifecycle", state: "turn_started", detail: null },
					createdAtMs: 1,
				},
			},
		];
		current.activeTurn = {
			turnId: "turn-1",
			clientMessageId: "message-1",
		};
		const delta = page(129);
		delta.rows = Array.from({ length: 128 }, (_, index) => row(index + 2));
		delta.activeTurn = current.activeTurn;

		const bounded = convergeAgentChatDelta(
			current,
			delta,
			{ agentId: "agent-1", interactionSessionId: "interaction-1" },
			128,
		);

		expect(bounded.rows[0]?.cursor.sequence).toBe(2);
		expect(activeAgentChatTurn(bounded)).toEqual({
			turnId: "turn-1",
			clientMessageId: "message-1",
		});
	});

	it("groups unkeyed provider output inside the one durable active turn", () => {
		const transcript = page(5);
		transcript.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: "turn-start",
					turnId: "turn-1",
					clientMessageId: "message-1",
					providerMessageId: null,
					body: { type: "lifecycle", state: "turn_started", detail: null },
					createdAtMs: 1_000,
				},
			},
			{
				cursor: { epoch: "timeline-1", sequence: 2 },
				item: {
					itemId: "user",
					turnId: "turn-1",
					clientMessageId: "message-1",
					providerMessageId: null,
					body: { type: "message", role: "user", markdown: "hello" },
					createdAtMs: 1_000,
				},
			},
			{
				cursor: { epoch: "timeline-1", sequence: 3 },
				item: {
					itemId: "assistant",
					turnId: null,
					clientMessageId: null,
					providerMessageId: "provider-message-1",
					body: {
						type: "message",
						role: "assistant",
						markdown: "## Answer",
					},
					createdAtMs: 2_000,
				},
			},
			{
				cursor: { epoch: "timeline-1", sequence: 4 },
				item: {
					itemId: "evidence",
					turnId: null,
					clientMessageId: null,
					providerMessageId: null,
					body: {
						type: "provider_evidence",
						namespace: "claude",
						kind: "usage",
						value: {},
					},
					createdAtMs: 2_500,
				},
			},
			{
				cursor: { epoch: "timeline-1", sequence: 5 },
				item: {
					itemId: "turn-complete",
					turnId: null,
					clientMessageId: "message-1",
					providerMessageId: null,
					body: { type: "lifecycle", state: "turn_completed", detail: null },
					createdAtMs: 4_200,
				},
			},
		];

		expect(projectAgentChatTranscript(transcript.rows)).toEqual([
			{
				kind: "turn",
				key: "timeline-1:1",
				turnId: "turn-1",
				clientMessageId: "message-1",
				rows: [
					{
						key: "timeline:timeline-1:2",
						revision: "timeline-1:2",
						timeline: transcript.rows[1],
					},
					{
						key: "timeline:timeline-1:3",
						revision: "timeline-1:3",
						timeline: transcript.rows[2],
					},
				],
				state: "completed",
				workedMs: 3200,
				assistantMarkdown: "## Answer",
			},
		]);
	});

	it("recovers a completed turn when its start was cut off by pagination", () => {
		const transcript = page(2);
		transcript.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 127 },
				item: {
					itemId: "assistant-tail",
					turnId: null,
					clientMessageId: null,
					providerMessageId: "provider-message-tail",
					body: {
						type: "message",
						role: "assistant",
						markdown: "Tail answer",
					},
					createdAtMs: 3_000,
				},
			},
			{
				cursor: { epoch: "timeline-1", sequence: 128 },
				item: {
					itemId: "turn-complete-tail",
					turnId: null,
					clientMessageId: "message-tail",
					providerMessageId: null,
					body: { type: "lifecycle", state: "turn_completed", detail: null },
					createdAtMs: 4_000,
				},
			},
		];

		expect(projectAgentChatTranscript(transcript.rows)).toEqual([
			{
				kind: "turn",
				key: "timeline-1:127",
				turnId: null,
				clientMessageId: "message-tail",
				rows: [
					{
						key: "timeline:timeline-1:127",
						revision: "timeline-1:127",
						timeline: transcript.rows[0],
					},
				],
				state: "completed",
				workedMs: null,
				assistantMarkdown: "Tail answer",
			},
		]);
	});

	it("shows an ended call's input when its started row has none, also from a page that opens between the two", () => {
		const row = (sequence: number, body: AgentTimelineRowV1["item"]["body"]): AgentTimelineRowV1 => ({
			cursor: { epoch: "timeline-1", sequence },
			item: {
				itemId: `item-${sequence}`,
				turnId: null,
				clientMessageId: null,
				providerMessageId: null,
				body,
				createdAtMs: sequence,
			},
		});
		const call = { type: "tool", toolCallId: "call-1", name: "Bash" } as const;
		const rows = [
			row(1, { type: "lifecycle", state: "turn_started", detail: null }),
			row(2, { ...call, state: "running", input: null, output: null }),
			row(3, { ...call, state: "completed", input: { command: "ls" }, output: "README.md" }),
		];
		const ended = { state: "completed", input: { command: "ls" }, output: "README.md" };

		const newestPage = projectAgentChatTranscript(rows.slice(2));
		expect(newestPage).toHaveLength(1);
		expect(newestPage[0]).toMatchObject({ kind: "row", row: { timeline: { item: { body: ended } } } });

		const [turn] = projectAgentChatTranscript(rows);
		if (turn?.kind !== "turn") throw new Error("expected a turn block");
		expect(turn.rows).toHaveLength(1);
		expect(turn.rows[0]).toMatchObject({ timeline: { item: { body: ended } } });
	});

	it("keeps one latest tool snapshot at its first turn position", () => {
		const transcript = page(5);
		transcript.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: "turn-start",
					turnId: "turn-1",
					clientMessageId: "message-1",
					providerMessageId: null,
					body: { type: "lifecycle", state: "turn_started", detail: null },
					createdAtMs: 1,
				},
			},
			{
				cursor: { epoch: "timeline-1", sequence: 2 },
				item: {
					itemId: "tool-running",
					turnId: null,
					clientMessageId: null,
					providerMessageId: "provider-tool-1",
					body: {
						type: "tool",
						toolCallId: "tool-call-1",
						name: "Read",
						state: "running",
						input: { file_path: "README.md" },
						output: null,
					},
					createdAtMs: 2,
				},
			},
			{
				cursor: { epoch: "timeline-1", sequence: 3 },
				item: {
					itemId: "assistant-after-tool",
					turnId: null,
					clientMessageId: null,
					providerMessageId: "provider-message-1",
					body: { type: "message", role: "assistant", markdown: "Done" },
					createdAtMs: 3,
				},
			},
			{
				cursor: { epoch: "timeline-1", sequence: 4 },
				item: {
					itemId: "tool-completed",
					turnId: null,
					clientMessageId: null,
					providerMessageId: "provider-tool-1",
					body: {
						type: "tool",
						toolCallId: "tool-call-1",
						name: "Read",
						state: "completed",
						input: null,
						output: "contents",
					},
					createdAtMs: 4,
				},
			},
			{
				cursor: { epoch: "timeline-1", sequence: 5 },
				item: {
					itemId: "turn-completed",
					turnId: null,
					clientMessageId: "message-1",
					providerMessageId: null,
					body: { type: "lifecycle", state: "turn_completed", detail: null },
					createdAtMs: 5,
				},
			},
		];

		const [turn] = projectAgentChatTranscript(transcript.rows);
		if (turn?.kind !== "turn") throw new Error("expected a turn block");
		expect(turn.state).toBe("completed");
		expect(turn.rows).toHaveLength(2);
		expect(turn.rows[0]).toMatchObject({
			key: "tool:tool-call-1",
			revision: "timeline-1:2|timeline-1:4",
			timeline: {
				item: {
					itemId: "tool-completed",
					body: {
						type: "tool",
						input: { file_path: "README.md" },
						output: "contents",
						state: "completed",
					},
				},
			},
		});
		expect(turn.rows[1]?.timeline).toBe(transcript.rows[2]);

		const partial = projectAgentChatTranscript(transcript.rows.slice(1, 4));
		expect(partial).toHaveLength(2);
		expect(partial[0]).toMatchObject({
			kind: "row",
			row: {
				key: "tool:tool-call-1",
				revision: "timeline-1:2|timeline-1:4",
				timeline: {
					item: {
						itemId: "tool-completed",
						body: {
							type: "tool",
							input: { file_path: "README.md" },
							state: "completed",
						},
					},
				},
			},
		});
	});

	it("separates matching tool snapshots across partial history boundaries", () => {
		const transcript = page(3);
		transcript.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: "tool-running",
					turnId: null,
					clientMessageId: null,
					providerMessageId: "provider-tool-1",
					body: {
						type: "tool",
						toolCallId: "tool:call:1",
						name: "Read",
						state: "running",
						input: { file_path: "README.md" },
						output: null,
					},
					createdAtMs: 1,
				},
			},
			{
				cursor: { epoch: "timeline-1", sequence: 2 },
				item: {
					itemId: "history-boundary",
					turnId: null,
					clientMessageId: null,
					providerMessageId: null,
					body: {
						type: "history_boundary",
						reason: "page_cut",
						requestedAfterProviderSequence: 1,
						droppedThroughProviderSequence: 1,
					},
					createdAtMs: 2,
				},
			},
			{
				cursor: { epoch: "timeline-1", sequence: 3 },
				item: {
					itemId: "tool-completed",
					turnId: null,
					clientMessageId: null,
					providerMessageId: "provider-tool-1",
					body: {
						type: "tool",
						toolCallId: "tool:call:1",
						name: "Read",
						state: "completed",
						input: null,
						output: "contents",
					},
					createdAtMs: 3,
				},
			},
		];

		const projected = projectAgentChatTranscript(transcript.rows);
		const toolKeys = projected.flatMap((block) =>
			block.kind === "row" && block.row.timeline.item.body.type === "tool"
				? [block.key]
				: [],
		);
		expect(toolKeys).toHaveLength(2);
		expect(new Set(toolKeys).size).toBe(2);
	});

	it("derives tail facts from the exact controller-authoritative turn", () => {
		const transcript = page(3);
		transcript.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: "turn-start",
					turnId: "turn-1",
					clientMessageId: "message-1",
					providerMessageId: null,
					body: { type: "lifecycle", state: "turn_started", detail: null },
					createdAtMs: 1,
				},
			},
			{
				cursor: { epoch: "timeline-1", sequence: 2 },
				item: {
					itemId: "user-2",
					turnId: "turn-1",
					clientMessageId: "message-1",
					providerMessageId: null,
					body: { type: "message", role: "user", markdown: "second" },
					createdAtMs: 2,
				},
			},
			{
				cursor: { epoch: "timeline-1", sequence: 3 },
				item: {
					itemId: "tool-live",
					turnId: "turn-1",
					clientMessageId: "message-1",
					providerMessageId: "provider-tool-1",
					body: {
						type: "tool",
						toolCallId: "tool-call-1",
						name: "Bash",
						state: "running",
						input: null,
						output: null,
					},
					createdAtMs: 3,
				},
			},
		];
		const projected = projectAgentChatTranscript(transcript.rows);
		const facts = transcriptTailFacts(projected, {
			turnId: "turn-1",
			clientMessageId: "message-1",
		});
		expect(facts.lastUserKey).toBe("timeline:timeline-1:2");
		expect(facts.activeTurnRunningTool).toEqual({
			turnId: "turn-1",
			clientMessageId: "message-1",
			toolKey: "tool:tool-call-1",
		});
		expect(transcriptTailFacts(projected).activeTurnRunningTool).toBeNull();
	});

	it("counts Dure's notice neither as the person's prompt nor as when they sent it", () => {
		const transcript = page(4);
		const turnRow = (
			sequence: number,
			itemId: string,
			body: AgentTimelinePageV1["rows"][number]["item"]["body"],
		): AgentTimelinePageV1["rows"][number] => ({
			cursor: { epoch: "timeline-1", sequence },
			item: {
				itemId,
				turnId: "turn-1",
				clientMessageId: "message-1",
				providerMessageId: null,
				body,
				createdAtMs: sequence * 1000,
			},
		});
		transcript.rows = [
			turnRow(1, "turn-start", {
				type: "lifecycle",
				state: "turn_started",
				detail: null,
			}),
			turnRow(2, "user-2", {
				type: "message",
				role: "user",
				markdown: "Fix three issues with workers",
			}),
			turnRow(3, "notice-3", {
				type: "notice",
				notice: {
					kind: "child_results",
					parts: [
						{ agentId: "agent-5", name: "work-5", outcome: "turn_completed" },
					],
					revision: "3f2a",
				},
				markdown: "Your child Run **work-5** finished a turn.",
			}),
		];
		const projected = projectAgentChatTranscript(transcript.rows);
		const [turn] = projected;
		// The notice is part of the agent's turn, where it read it.
		expect(turn?.kind === "turn" && turn.rows.map(({ key }) => key)).toContain(
			"timeline:timeline-1:3",
		);
		const facts = transcriptTailFacts(projected, {
			turnId: "turn-1",
			clientMessageId: "message-1",
		});
		// The chip stays on the person's prompt, and the timer counts from it.
		expect(facts.lastUserKey).toBe("timeline:timeline-1:2");
		expect(facts.liveSinceMs).toBe(2000);
	});

	it("counts a turn Dure's notice began from that turn, not the person's earlier prompt", () => {
		const transcript = page(6);
		const row = (
			sequence: number,
			turn: { turnId: string; clientMessageId: string },
			body: AgentTimelinePageV1["rows"][number]["item"]["body"],
		): AgentTimelinePageV1["rows"][number] => ({
			cursor: { epoch: "timeline-1", sequence },
			item: {
				itemId: `row-${sequence}`,
				...turn,
				providerMessageId: null,
				body,
				createdAtMs: sequence * 60_000,
			},
		});
		const asked = { turnId: "turn-1", clientMessageId: "message-1" };
		const noticed = { turnId: "turn-2", clientMessageId: "child-results-1" };
		transcript.rows = [
			row(1, asked, { type: "lifecycle", state: "turn_started", detail: null }),
			row(2, asked, {
				type: "message",
				role: "user",
				markdown: "Fix three issues with workers",
			}),
			row(3, asked, { type: "lifecycle", state: "turn_completed", detail: null }),
			row(40, noticed, {
				type: "lifecycle",
				state: "turn_started",
				detail: null,
			}),
			row(41, noticed, {
				type: "notice",
				notice: {
					kind: "child_results",
					parts: [
						{ agentId: "agent-5", name: "work-5", outcome: "turn_completed" },
					],
					revision: "3f2a",
				},
				markdown: "Your child Run **work-5** finished a turn.",
			}),
		];
		const facts = transcriptTailFacts(
			projectAgentChatTranscript(transcript.rows),
			noticed,
		);
		expect(facts.lastUserKey).toBe("timeline:timeline-1:2");
		expect(facts.liveSinceMs).toBe(41 * 60_000);
	});

	it("segments consecutive tool rows into one strip without reordering", () => {
		const row = (key: string, type: "tool" | "message") => ({
			key,
			revision: key,
			timeline: {
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: {
					itemId: key,
					turnId: null,
					clientMessageId: null,
					providerMessageId: null,
					body:
						type === "tool"
							? ({
									type: "tool",
									toolCallId: key,
									name: "Read",
									state: "completed",
									input: null,
									output: null,
								} as const)
							: ({
									type: "message",
									role: "assistant",
									markdown: "hi",
								} as const),
					createdAtMs: 1,
				},
			},
		});
		const segments = segmentAgentChatRows([
			row("tool-1", "tool"),
			row("tool-2", "tool"),
			row("message-1", "message"),
			row("tool-3", "tool"),
		]);
		expect(
			segments.map((segment) =>
				segment.kind === "tools"
					? segment.rows.map((entry) => entry.key)
					: segment.key,
			),
		).toEqual([["tool-1", "tool-2"], "message-1", ["tool-3"]]);
		expect(segments.map((segment) => segment.key)).toEqual([
			"tools:tool-1",
			"message-1",
			"tools:tool-3",
		]);
	});

	function lifecycleRow(
		sequence: number,
		state:
			| "session_ready"
			| "session_failed"
			| "session_exited"
			| "turn_started"
			| "turn_completed"
			| "turn_failed"
			| "turn_canceled",
		ids: { turnId?: string; clientMessageId?: string } = {},
		detail: string | null = null,
	): AgentTimelinePageV1["rows"][number] {
		return {
			cursor: { epoch: "timeline-1", sequence },
			item: {
				itemId: `item-${sequence}`,
				turnId: ids.turnId ?? null,
				clientMessageId: ids.clientMessageId ?? null,
				providerMessageId: null,
				body: { type: "lifecycle", state, detail },
				createdAtMs: sequence * 1_000,
			},
		};
	}

	// Contract: a turn whose terminal lifecycle row was lost must not stay
	// projected as live once the timeline records that its runtime session is
	// gone. Row shape mirrors the 2026-08-29 production timeline
	// (claude-chat-58084d1f2f23b80a3d771ce1 seq 1387-1401) that kept a chat
	// pane on "Responding" for 29 hours.
	it("interrupts an open turn when its runtime session provably ended", () => {
		const rows = [
			lifecycleRow(1, "session_exited", {}, '{"reason":"sdk_stream_failed"}'),
			lifecycleRow(2, "turn_started", {
				turnId: "turn-1",
				clientMessageId: "message-1",
			}),
			{
				cursor: { epoch: "timeline-1", sequence: 3 },
				item: {
					itemId: "user-3",
					turnId: "turn-1",
					clientMessageId: "message-1",
					providerMessageId: null,
					body: {
						type: "message" as const,
						role: "user" as const,
						markdown: "hello?",
					},
					createdAtMs: 3_000,
				},
			},
			lifecycleRow(4, "session_ready"),
			lifecycleRow(5, "session_exited", {}, '{"code":0,"signal":null}'),
		];
		const stuck = page(5);
		stuck.rows = rows;

		expect(activeAgentChatTurn(stuck)).toBeUndefined();
		const turn = projectAgentChatTranscript(rows).find(
			(block) => block.kind === "turn",
		);
		expect(turn).toMatchObject({
			turnId: "turn-1",
			state: "interrupted",
			workedMs: null,
		});
	});

	it("keeps a turn live across its own lazy runtime spawn", () => {
		const rows = [
			lifecycleRow(1, "turn_started", {
				turnId: "turn-1",
				clientMessageId: "message-1",
			}),
			lifecycleRow(2, "session_ready"),
		];
		const live = page(2);
		live.rows = rows;
		live.activeTurn = {
			turnId: "turn-1",
			clientMessageId: "message-1",
		};

		expect(activeAgentChatTurn(live)).toEqual({
			turnId: "turn-1",
			clientMessageId: "message-1",
		});
		expect(
			projectAgentChatTranscript(rows).find((block) => block.kind === "turn"),
		).toMatchObject({ state: "active" });

		const completed = page(3);
		completed.rows = [...rows, lifecycleRow(3, "turn_completed", {
			clientMessageId: "message-1",
		})];
		expect(activeAgentChatTurn(completed)).toBeUndefined();
	});

	it("interrupts a turn on a warm session when that session is replaced", () => {
		const rows = [
			lifecycleRow(1, "session_ready"),
			lifecycleRow(2, "turn_started", {
				turnId: "turn-1",
				clientMessageId: "message-1",
			}),
			lifecycleRow(3, "session_ready"),
		];
		const replaced = page(3);
		replaced.rows = rows;

		expect(activeAgentChatTurn(replaced)).toBeUndefined();
		expect(
			projectAgentChatTranscript(rows).find((block) => block.kind === "turn"),
		).toMatchObject({ state: "interrupted" });
	});

	it("claims no outcome for a cloud turn Dure lost contact with", () => {
		const ids = { turnId: "turn-1", clientMessageId: "message-1" };
		const lost = { kind: "codex_cloud_contact_lost", reason: "Lost", cause: "Restarted", resumable: true };
		const state = (detail: object) =>
			projectAgentChatTranscript([
				lifecycleRow(1, "session_ready"),
				lifecycleRow(2, "turn_started", ids),
				lifecycleRow(3, "session_exited", ids, JSON.stringify(detail)),
				lifecycleRow(4, "session_ready", ids),
			]).find((block) => block.kind === "turn");
		expect(state(lost)).toMatchObject({ state: "contact_lost" });
		expect(state({ ...lost, kind: "other" })).toMatchObject({ state: "interrupted" });
	});

	it("says of a lost cloud turn whether the answer Dure asked for came (#4436)", () => {
		const ids = { turnId: "turn-1", clientMessageId: "message-1" };
		const detail = { kind: "codex_cloud_contact_lost", reason: "Lost", cause: "Restarted", resumable: true, followed: true };
		const exit = lifecycleRow(3, "session_exited", ids, JSON.stringify(detail));
		const id = `cloud-answer-${exit.item.itemId}`;
		const queued = (sequence: number, state: "queued" | "dispatched" | "canceled", clientMessageId = id) => {
			const one = row(sequence);
			one.item = { ...one.item, turnId: null, clientMessageId, body: { type: "queued_input", state } };
			return one;
		};
		const asked = { turnId: "turn-2", clientMessageId: id };
		const became = (...after: AgentTimelineRowV1[]) =>
			projectAgentChatTranscript([
				lifecycleRow(1, "session_ready"),
				lifecycleRow(2, "turn_started", ids),
				exit,
				lifecycleRow(4, "session_ready", ids),
				...after,
			]).flatMap((block) => (block.kind === "row" && block.row.timeline.item.itemId === exit.item.itemId ? [block.row.lostAnswer] : []));
		const runs = [queued(5, "queued"), queued(6, "dispatched"), lifecycleRow(7, "turn_started", asked)];
		expect(became()).toEqual([undefined]);
		expect(became(queued(5, "queued"))).toEqual([undefined]);
		expect(became(...runs)).toEqual([undefined]);
		expect(became(...runs, lifecycleRow(8, "turn_completed", asked))).toEqual(["arrived"]);
		expect(became(...runs, lifecycleRow(8, "turn_completed", asked), lifecycleRow(9, "turn_started", { turnId: "turn-3", clientMessageId: "message-3" }))).toEqual(["arrived"]);
		expect(became(...runs, lifecycleRow(8, "turn_failed", asked))).toEqual(["missed"]);
		const restart = lifecycleRow(8, "session_exited", asked, JSON.stringify(detail));
		const retry = { turnId: "turn-3", clientMessageId: `cloud-answer-${restart.item.itemId}` };
		const interrupted = [...runs, restart, lifecycleRow(9, "session_ready", asked)];
		expect(became(...interrupted, queued(10, "queued", retry.clientMessageId))).toEqual([undefined]);
		expect(became(...interrupted, queued(10, "canceled", retry.clientMessageId))).toEqual(["missed"]);
		expect(became(...interrupted, lifecycleRow(10, "turn_started", retry), lifecycleRow(11, "turn_completed", retry))).toEqual(["arrived"]);
		expect(became(queued(5, "queued"), queued(6, "canceled"))).toEqual(["missed"]);
		expect(became(lifecycleRow(5, "turn_started", { turnId: "turn-3", clientMessageId: "message-3" }))).toEqual(["missed"]);
	});

	it("shows where a cloud turn's changes are below that turn", () => {
		const ids = { turnId: "turn-1", clientMessageId: "message-1" };
		const result = row(4);
		result.item.body = {
			type: "provider_evidence",
			namespace: "dure",
			kind: "cloud_result",
			value: { branch: "codex/dure-1", commit: "a", state: "here" },
		};
		const asked = row(3);
		asked.item.body = {
			type: "provider_evidence",
			namespace: "dure",
			kind: "cloud_push_request",
			value: { branch: "codex/dure-1", repository: "private" },
		};
		// What Dure added to the message stays in the turn, right below it.
		const [turn] = projectAgentChatTranscript([lifecycleRow(1, "turn_started", ids), row(2), asked]);
		expect(turn?.kind === "turn" && turn.rows.map((shown) => shown.timeline)).toEqual([row(2), asked]);
		const rows = [lifecycleRow(2, "turn_started", ids), row(3), result];
		const kinds = (all: AgentTimelinePageV1["rows"]) =>
			projectAgentChatTranscript(all).map((block) =>
				block.kind === "row" ? block.row.timeline.item.body.type : block.kind,
			);
		const ended = lifecycleRow(5, "turn_completed", ids);
		expect(kinds([...rows, ended])).toEqual(["turn", "provider_evidence"]);
		// The start of the turn is on an earlier page.
		expect(kinds([...rows.slice(1), ended])).toEqual(["turn", "provider_evidence"]);
		expect(kinds(rows)).toEqual(["turn"]);
		// So do changes that the turn left in the cloud.
		const left = row(4);
		left.item.body = {
			...result.item.body,
			kind: "cloud_changes_waiting",
			value: { branch: "codex/dure-1", repository: "public" },
		};
		expect(kinds([...rows.slice(0, 2), left, ended])).toEqual(["turn", "provider_evidence"]);
		// The agent's own line saying so is left out, and nothing else is.
		const words = (markdown: string, waits = true) => {
			const answer = row(3);
			answer.item.body = { type: "message", role: "assistant", markdown };
			const [turn] = projectAgentChatTranscript([rows[0], answer, ...(waits ? [left] : []), ended]);
			return turn?.kind === "turn" && turn.assistantMarkdown;
		};
		expect(words("Fixed.\n\n**Changes not pushed.**\n")).toBe("Fixed.");
		expect(words("Changes not pushed.")).toBe("");
		expect(words("Changes not pushed.\n\nThey wait.")).toBe("Changes not pushed.\n\nThey wait.");
		expect(words("Fixed.\n\nChanges not pushed.", false)).toBe("Fixed.\n\nChanges not pushed.");
		// It stays with its own turn when another follows.
		const next = [
			lifecycleRow(6, "turn_started", { turnId: "turn-2", clientMessageId: "message-2" }),
			row(7),
			lifecycleRow(8, "turn_completed", { turnId: "turn-2", clientMessageId: "message-2" }),
		];
		expect(kinds([result, ended, ...next])).toEqual(["provider_evidence", "turn"]);
		const lost = lifecycleRow(5, "session_exited", ids);
		expect(kinds([lifecycleRow(1, "session_ready"), ...rows, lost, ...next]).filter((kind) => kind !== "lifecycle")).toEqual([
			"turn",
			"provider_evidence",
			"turn",
		]);
	});

	// Its person pressed Stop and the provider ended without acting on it:
	// Dure ends the turn as stopped when it replaces the runtime (#3633).
	it("shows a turn as stopped when the row that ends it after its session says so", () => {
		const ids = { turnId: "turn-1", clientMessageId: "message-1" };
		const ended = [
			lifecycleRow(1, "session_ready"),
			lifecycleRow(2, "turn_started", ids),
			lifecycleRow(3, "session_exited", {}, '{"code":null,"signal":"SIGKILL"}'),
		];
		const turns = (rows: AgentTimelinePageV1["rows"]) =>
			projectAgentChatTranscript(rows).filter((block) => block.kind === "turn");

		expect(
			turns([
				...ended,
				lifecycleRow(4, "turn_canceled", ids),
				lifecycleRow(5, "session_ready"),
			]),
		).toMatchObject([{ turnId: "turn-1", state: "canceled", workedMs: null }]);
		// Until the runtime is replaced, and for a turn the replacement cut,
		// whatever a provider says of that turn later.
		expect(turns(ended)).toMatchObject([{ state: "interrupted" }]);
		expect(
			turns([
				...ended,
				lifecycleRow(4, "turn_failed", ids, "runtime_replaced"),
				lifecycleRow(5, "session_ready"),
				lifecycleRow(6, "turn_canceled", ids),
			]),
		).toMatchObject([{ state: "interrupted" }]);
		// And for a turn its next runtime ran again, which the person then
		// stopped there.
		expect(
			turns([
				...ended,
				lifecycleRow(4, "session_ready"),
				lifecycleRow(5, "turn_started", ids),
				lifecycleRow(6, "turn_canceled", ids),
			]),
		).toMatchObject([{ state: "interrupted" }, { state: "canceled" }]);
	});
});

describe("a compaction in a Chat agent's conversation", () => {
	/** One turn of a Chat agent: its prompt, then what the agent's provider
	 * recorded in it. */
	const turn = (
		prompt: string,
		...recorded: AgentTimelinePageV1["rows"][number]["item"]["body"][]
	): AgentTimelinePageV1["rows"] => {
		const item = (
			sequence: number,
			body: AgentTimelinePageV1["rows"][number]["item"]["body"],
			clientMessageId: string | null = "message-1",
		) => ({
			cursor: { epoch: "timeline-1", sequence },
			item: {
				itemId: `item-${sequence}`,
				turnId: sequence === 1 ? "turn-1" : null,
				clientMessageId,
				providerMessageId: null,
				body,
				createdAtMs: sequence,
			},
		});
		return [
			item(1, { type: "lifecycle", state: "turn_started", detail: null }),
			item(2, { type: "message", role: "user", markdown: prompt }),
			...recorded.map((body, index) => item(3 + index, body)),
			item(3 + recorded.length, {
				type: "lifecycle",
				state: "turn_completed",
				detail: null,
			}),
		];
	};
	const shown = (rows: AgentTimelinePageV1["rows"]) =>
		projectAgentChatTranscript(rows).flatMap((block) =>
			(block.kind === "turn" ? block.rows : [block.row]).map(
				({ timeline }) => timeline.item.body.type,
			),
		);

	it("shows the summary in place of the /compact the person typed for it", () => {
		expect(
			shown(
				turn("/compact keep the tests", {
					type: "conversation_summary",
					markdown: "Summary",
					trigger: "manual",
					command: "/compact keep the tests",
				}),
			),
		).toEqual(["conversation_summary"]);
	});

	it("keeps a prompt of the same turn that is not the command", () => {
		expect(
			shown(
				turn("Fix the menu.", {
					type: "conversation_summary",
					markdown: "Summary",
					trigger: "manual",
					command: "/compact",
				}),
			),
		).toEqual(["message", "conversation_summary"]);
	});

	it("keeps the prompt of a turn the provider compacted by itself", () => {
		expect(
			shown(
				turn(
					"Open the pull request.",
					{ type: "conversation_summary", markdown: "Summary", trigger: "auto" },
					{ type: "message", role: "assistant", markdown: "Opened." },
				),
			),
		).toEqual(["message", "conversation_summary", "message"]);
	});
});

describe("waiting inputs", () => {
	it.each(["remote_message", "child_results", "account_move"] as const)("shows a %s steer once when its live delta is followed by a queued fallback", (kind) => {
		const notice = row(1);
		notice.item.clientMessageId = "remote-1";
		notice.item.body = {
			type: "notice",
			notice: kind === "remote_message" ? {
				kind,
				revision: "remote-message",
				sender: { label: "builder" },
			} : kind === "child_results" ? {
				kind,
				revision: "child-result",
				parts: [{ agentId: null, name: "builder", outcome: "turn_completed" }],
			} : { kind, revision: "account-move", stoppedBy: "usage_limit" },
			markdown: "The build is green.",
		};
		expect(projectAgentChatTranscript([notice])).toHaveLength(1);
		const unconfirmed = row(2);
		unconfirmed.item.clientMessageId = "remote-1-queued";
		unconfirmed.item.body = {
			type: "provider_evidence", namespace: "dure.delivery", kind: "unconfirmed",
			value: { queuedClientMessageId: "remote-1-queued" },
		};
		expect(projectAgentChatTranscript([notice, unconfirmed])).toEqual(projectAgentChatTranscript([notice]));
		expect(projectAgentChatTranscript([unconfirmed])).toEqual([]);
		expect(
			projectAgentChatTranscript(
				[notice],
				[{ clientMessageId: "remote-1-queued" }],
			),
		).toEqual([]);
		const fallback = row(2);
		fallback.item.clientMessageId = "remote-1-queued";
		fallback.item.body = { type: "queued_input", state: "dispatched" };
		const taken = row(3);
		taken.item.clientMessageId = "remote-1-queued";
		taken.item.body = notice.item.body;
		const blocks = projectAgentChatTranscript([notice, fallback, taken]);
		const shown = blocks.flatMap((block) =>
			block.kind === "turn" ? block.rows : [block.row],
		);
		expect(
			shown
				.filter(({ timeline }) => timeline.item.body.type === "notice")
				.map(({ timeline }) => timeline),
		).toEqual([taken]);
		notice.item.body = {
			type: "provider_evidence", namespace: "dure.delivery", kind: "refused_steer",
			value: { queuedClientMessageId: "remote-1-queued" },
		};
		expect(projectAgentChatTranscript([notice])).toEqual([]);
		expect(projectAgentChatTranscript([notice, taken])).toEqual(projectAgentChatTranscript([taken]));
	});

	const queued = (
		sequence: number,
		markdown?: string,
	): AgentTimelinePageV1["rows"][number] => ({
		...row(sequence),
		item: {
			...row(sequence).item,
			body: { type: "queued_input", state: "queued", markdown },
		},
	});

	it("takes a queued input with its text off the conversation", () => {
		const rows = [row(1), queued(2, "Also check the logs"), row(3)];
		expect(splitWaitingInputs(rows)).toEqual({
			rows: [row(1), row(3)],
			waiting: [{ key: "item-2", markdown: "Also check the logs" }],
		});
	});

	it("leaves the rows as they are when nothing waits", () => {
		// A Chat session's queued input carries no text; its composer shows it.
		const rows = [row(1), queued(2)];
		const split = splitWaitingInputs(rows);
		expect(split.rows).toBe(rows);
		expect(split.waiting).toEqual([]);
	});
});

describe("turn failure reason projection", () => {
	it("carries the shared reason token on a failed turn block", () => {
		const start = row(1);
		start.item.turnId = "turn-9";
		start.item.clientMessageId = "message-9";
		start.item.body = { type: "lifecycle", state: "turn_started", detail: null };
		const failed = row(2);
		failed.item.turnId = "turn-9";
		failed.item.clientMessageId = "message-9";
		failed.item.body = {
			type: "lifecycle",
			state: "turn_failed",
			detail: "authentication_failed",
		};
		const [turn] = projectAgentChatTranscript([start, failed]);
		expect(turn).toMatchObject({
			kind: "turn",
			state: "failed",
			failure: {
				copy: "agents.chat.turnFailure.authenticationFailed",
				detail: null,
				recoveries: ["sign_in", "switch_account"],
			},
		});

		failed.item.body = { type: "lifecycle", state: "turn_failed", detail: null };
		const [plain] = projectAgentChatTranscript([start, failed]);
		expect(plain).toMatchObject({ kind: "turn", state: "failed" });
		expect(plain && "failure" in plain).toBe(false);
	});

	it("offers to send a turn's message again only while the turn is just that message", () => {
		type Body = AgentTimelinePageV1["rows"][number]["item"]["body"];
		const started: Body = {
			type: "lifecycle",
			state: "turn_started",
			detail: null,
		};
		const asked: Body = {
			type: "message",
			role: "user",
			markdown: "finish the report",
		};
		const recoveriesOf = (...held: Body[]) => {
			const bodies: Body[] = [
				...held,
				{
					type: "provider_evidence",
					namespace: "provider.claude",
					kind: "turn_failure_cause",
					value: { error: "server_error", status: 529 },
				},
				{ type: "lifecycle", state: "turn_failed", detail: "provider_error" },
			];
			const blocks = projectAgentChatTranscript(
				bodies.map((body, index) => {
					const next = row(index + 1);
					next.item.clientMessageId = "message-9";
					next.item.body = body;
					return next;
				}),
			);
			const turn = blocks[blocks.length - 1];
			return turn?.kind === "turn" ? turn.failure?.recoveries : undefined;
		};
		const recoveries = (...between: Body[]) =>
			recoveriesOf(started, asked, ...between);
		expect(recoveries()).toEqual(["retry"]);
		// The session coming up for the turn, or its queue, is not work.
		expect(
			recoveries(
				{ type: "lifecycle", state: "session_ready", detail: null },
				{ type: "queued_input", state: "dispatched" },
			),
		).toEqual(["retry"]);
		// The start scrolled out of the loaded rows, and the work with it: only
		// a later message is left beside the failure.
		expect(
			recoveriesOf({ type: "queued_input", state: "dispatched" }, asked),
		).toEqual([]);
		// Something else opened the turn, and the message only joined it.
		expect(
			recoveriesOf(started, { type: "inbox_wake" } as Body, asked),
		).toEqual([]);
		const work: Body[] = [
			{ type: "message", role: "assistant", markdown: "Started" },
			{ type: "reasoning", text: "Reading the notes" },
			{
				type: "tool",
				toolCallId: "tool-1",
				name: "Bash",
				state: "completed",
				input: null,
				output: "ok",
			},
			// What the person added to the turn would be left out.
			{ type: "message", role: "user", markdown: "and the summary" },
		];
		for (const body of work)
			expect(recoveries(body), JSON.stringify(body)).toEqual([]);
	});

	it("offers it too where what the person added was refused as a steer and waits in the queue", () => {
		type Body = AgentTimelinePageV1["rows"][number]["item"]["body"];
		const at = (sequence: number, clientMessageId: string | null, body: Body) => {
			const next = row(sequence);
			next.item.turnId = clientMessageId === "added-1-queued" ? null : "turn-9";
			next.item.clientMessageId = clientMessageId;
			next.item.body = body;
			return next;
		};
		const failed = (copy: Body[]) =>
			projectAgentChatTranscript([
				at(1, "message-9", { type: "lifecycle", state: "turn_started", detail: null }),
				at(2, "message-9", { type: "message", role: "user", markdown: "finish the report" }),
				at(3, "added-1", { type: "message", role: "user", markdown: "and the summary" }),
				...copy.map((body, index) => at(4 + index, "added-1-queued", body)),
				at(8, "message-9", {
					type: "provider_evidence",
					namespace: "provider.claude",
					kind: "turn_failure_cause",
					value: { error: "server_error", status: 529 },
				}),
				at(9, "message-9", { type: "lifecycle", state: "turn_failed", detail: "provider_error" }),
			]).find((block) => block.kind === "turn");
		const recoveries = (copy: Body[]) => {
			const turn = failed(copy);
			return turn?.kind === "turn" ? turn.failure?.recoveries : undefined;
		};
		// The turn never had what was added: sent again, its message leaves
		// nothing out, and what was added runs from the queue.
		expect(recoveries([{ type: "queued_input", state: "queued" }])).toEqual(["retry"]);
		// What the turn did take would be left out.
		expect(recoveries([])).toEqual([]);
	});

	it("shows a turn Claude ran on its own that its limit stopped as a failed turn", () => {
		// The rows a turn with no prompt writes when its limit refuses it, all
		// under the ID the driver named it by (#2790).
		const own = (
			sequence: number,
			body: AgentTimelinePageV1["rows"][number]["item"]["body"],
		) => {
			const next = row(sequence);
			next.item.clientMessageId = "provider-turn-result-1";
			next.item.body = body;
			return next;
		};
		const words = "You've hit your weekly limit · resets 11:37am (UTC)";
		const [turn, ...rest] = projectAgentChatTranscript([
			own(1, {
				type: "provider_evidence",
				namespace: "provider.claude",
				kind: "turn_failure_cause",
				value: { error: "rate_limit", status: 429 },
			}),
			own(2, {
				type: "error",
				code: "provider_assistant_error",
				message: words,
			}),
			own(3, { type: "lifecycle", state: "turn_failed", detail: "rate_limit" }),
		]);
		expect(rest).toEqual([]);
		expect(turn).toMatchObject({
			kind: "turn",
			state: "failed",
			clientMessageId: "provider-turn-result-1",
			failure: { detail: `HTTP 429 · ${words}`, recoveries: ["switch_account"] },
		});
		expect(turn?.kind === "turn" && turn.rows).toEqual([]);
	});

	it("draws nothing for a Chat's turn settings and leaves its turn whole, as a window that predates them does", () => {
		const start = row(1);
		start.item.clientMessageId = "message-1";
		start.item.body = { type: "lifecycle", state: "turn_started", detail: null };
		const settings = (sequence: number, phase: string) => {
			const evidence = row(sequence);
			evidence.item.body = {
				type: "provider_evidence",
				namespace: "provider.codex",
				kind: "turn_settings",
				value: { phase, model: "gpt-5.4", effort: "high" },
			};
			return evidence;
		};
		const answer = row(3);
		answer.item.clientMessageId = "message-1";
		const completed = row(4);
		completed.item.clientMessageId = "message-1";
		completed.item.body = { type: "lifecycle", state: "turn_completed", detail: null };
		const plain = [start, answer, completed];
		const withSettings = [start, settings(2, "started"), answer, completed, settings(5, "ran")];

		expect(projectAgentChatTranscript(withSettings)).toEqual(
			projectAgentChatTranscript(plain),
		);
		const current = page(5);
		current.rows = withSettings;
		// Nor is it the agent's activity.
		expect(observedConversationActivity(current).at).toBe(4);
	});

	it("reads a failed turn's provider cause into its failure, not as rows of its own", () => {
		const start = row(1);
		start.item.clientMessageId = "message-9";
		start.item.body = { type: "lifecycle", state: "turn_started", detail: null };
		const cause = row(2);
		cause.item.clientMessageId = "message-9";
		cause.item.body = {
			type: "provider_evidence",
			namespace: "provider.claude",
			kind: "turn_failure_cause",
			value: { error: "unknown", status: 400 },
		};
		const words = row(3);
		words.item.clientMessageId = "message-9";
		const text =
			"API Error: 400 Claude Code 2.1.234 does not support this model; version 2.1.290 or newer is required.";
		words.item.body = { type: "error", code: "provider_assistant_error", message: text };
		// An error row from before the cause was recorded names no prompt and
		// stays a row of its own.
		const older = row(4);
		older.item.body = { type: "error", code: "provider_assistant_error", message: "unknown" };
		const failed = row(5);
		failed.item.clientMessageId = "message-9";
		failed.item.body = { type: "lifecycle", state: "turn_failed", detail: "provider_error" };

		const [turn] = projectAgentChatTranscript([start, cause, words, older, failed]);
		expect(turn).toMatchObject({
			kind: "turn",
			state: "failed",
			failure: {
				copy: "agents.chat.turnFailure.requestRejected",
				detail: text,
				recoveries: ["choose_model"],
			},
		});
		expect(
			turn?.kind === "turn" && turn.rows.map(({ timeline }) => timeline.item.itemId),
		).toEqual(["item-4"]);
	});
});

describe("a failed turn sent again", () => {
	it.each(resendVectors.cases)("follows the shared vectors: $case", (vector) => {
		// As a page crosses: some evidence, such as a compaction's, reads as a
		// row of its own.
		const read = parseAgentTimelineReadV1(
			{
				type: "page",
				page: {
					...page(vector.rows.length),
					rows: vector.rows,
					queuedInputs: {
						interactionSessionId: "interaction-1",
						inputs: [],
						nextAfter: null,
					},
				},
			},
			{
				schemaVersion: 1,
				interactionSessionId: "interaction-1",
				direction: "tail",
				cursor: null,
				limit: 128,
			},
		);
		if (read?.type !== "page") throw new Error("the page does not read");
		const failure = projectAgentChatTranscript(read.page.rows).flatMap((block) =>
			block.kind === "turn" && block.failure ? [block.failure] : [],
		);
		expect(failure).toHaveLength(1);
		expect(failure[0]?.recoveries.includes("retry")).toBe(
			vector.onlyItsMessage,
		);
	});
});

describe("a start nobody confirmed (#4817)", () => {
	type Row = AgentTimelinePageV1["rows"][number];
	const at = (sequence: number, clientMessageId: string | null, body: Row["item"]["body"]): Row => {
		const next = row(sequence);
		next.item.clientMessageId = clientMessageId;
		next.item.turnId = clientMessageId && "turn-1";
		next.item.body = body;
		return next;
	};
	const started = at(1, "message-1", { type: "lifecycle", state: "turn_started", detail: null });
	const asked = at(2, "message-1", { type: "message", role: "user", markdown: "finish this" });
	const saysSo = at(3, "message-1", {
		type: "error",
		code: "agent_conversation_turn_unconfirmed",
		message: DELIVERY_UNCONFIRMED_WORDS,
	});
	const failed = at(4, "message-1", { type: "lifecycle", state: "turn_failed", detail: "provider_error" });
	const confirmed = (sequence: number) =>
		at(sequence, "message-1", {
			type: "provider_evidence",
			namespace: "dure.delivery",
			kind: "confirmed",
			value: { clientMessageId: "message-1" },
		});
	const again = at(6, "message-1", { type: "lifecycle", state: "turn_started", detail: null });
	const answer = at(7, null, { type: "message", role: "assistant", markdown: "Done." });
	const ended = (state: "turn_completed" | "turn_failed") =>
		at(8, "message-1", { type: "lifecycle", state, detail: state === "turn_failed" ? "provider_error" : null });
	const turns = (rows: Row[]) =>
		projectAgentChatTranscript(rows).map((block) =>
			block.kind === "turn"
				? { state: block.state, rows: block.rows.map(({ timeline }) => timeline.item.body.type), copy: block.failure?.copy }
				: block.row.timeline.item.body.type,
		);

	it("reads as not confirmed, said once, and as a failure where its host refused it", () => {
		expect(turns([started, asked, saysSo, failed])).toEqual([
			{ state: "failed", rows: ["message"], copy: "work.conversations.deliveryUnconfirmed" },
		]);
		expect(turns([started, asked, failed])).toEqual([
			{ state: "failed", rows: ["message"], copy: "agents.chat.turnFailure.providerError" },
		]);
		// The page may begin after the message.
		expect(turns([saysSo, failed])).toEqual([
			{ state: "failed", rows: [], copy: "work.conversations.deliveryUnconfirmed" },
		]);
	});

	it("goes on as one turn once the provider's event came, and ends as that turn ends", () => {
		const settled = [started, asked, confirmed(3), confirmed(4), confirmed(5), again, answer];
		expect(turns(settled)).toEqual([{ state: "active", rows: ["message", "message"], copy: undefined }]);
		expect(turns([...settled, ended("turn_completed")])).toEqual([
			{ state: "completed", rows: ["message", "message"], copy: undefined },
		]);
		expect(turns([...settled, ended("turn_failed")])).toEqual([
			{ state: "failed", rows: ["message", "message"], copy: "agents.chat.turnFailure.providerError" },
		]);
	});

	it("settles what a window already shows when the event arrives", () => {
		const shown = { ...page(4), rows: [started, asked, saysSo, failed] };
		const delta = { ...page(6), rows: [confirmed(5), again] };
		const settled = convergeAgentChatDelta(shown, delta, { agentId: "agent-1", interactionSessionId: "interaction-1" });
		expect(turns(settled.rows)).toEqual([{ state: "active", rows: ["message"], copy: undefined }]);
	});
});

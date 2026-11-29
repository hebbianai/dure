import { describe, expect, it } from "vitest";
import type {
	AgentChatProjectedRow,
	AgentChatTurnBlock,
} from "@/lib/agents/chat/agentChatProjection";
import { agentChatTimelineItems } from "@/lib/agents/chat/agentChatTimelineItems";

function row(sequence: number): AgentChatProjectedRow {
	return {
		key: `row:${sequence}`,
		revision: `epoch:${sequence}`,
		timeline: {
			cursor: { epoch: "epoch", sequence },
			item: {
				itemId: `item:${sequence}`,
				turnId: "turn",
				clientMessageId: "client",
				providerMessageId: null,
				createdAtMs: sequence,
				body: {
					type: "message",
					role: "assistant",
					markdown: `Answer ${sequence}`,
				},
			},
		},
	};
}

function turn(rows: AgentChatProjectedRow[]): AgentChatTurnBlock {
	return {
		kind: "turn",
		key: "turn-span",
		turnId: "turn",
		clientMessageId: "client",
		rows,
		state: "completed",
		assistantMarkdown: "Complete answer for copying",
		workedMs: 90_000,
	};
}

describe("agentChatTimelineItems", () => {
	it("windows individual messages even when one turn contains the entire history", () => {
		const source = turn(
			Array.from({ length: 1_000 }, (_, index) => row(index)),
		);
		const items = agentChatTimelineItems([source]);
		expect(items.filter((item) => item.kind === "segment")).toHaveLength(1_000);
		// The footer row has room, so the copy goes there.
		expect(items[items.length - 2]).toMatchObject({
			kind: "segment",
			closes: false,
		});
		expect(items[items.length - 2]?.copyText).toBeUndefined();
		expect(items[items.length - 1]).toEqual({
			kind: "footer",
			key: "footer:turn-span",
			note: { workedMs: 90_000, outcome: null },
			closes: true,
			copyText: "Complete answer for copying",
		});
		const keys = new Set(items.map((item) => item.key));
		expect(keys.size).toBe(items.length);
	});

	it("preserves message identity when prepend regroups a standalone row into a turn", () => {
		const retained = row(2);
		const before = agentChatTimelineItems([
			{ kind: "row", key: retained.key, row: retained },
		]);
		const after = agentChatTimelineItems([turn([row(1), retained])]);
		expect(after[1]?.key).toBe(before[0]?.key);
	});

	it("keeps consecutive tools grouped and the active turn footer absent", () => {
		const tools = [row(1), row(2)];
		for (const tool of tools) {
			tool.timeline.item.body = {
				type: "tool",
				toolCallId: tool.key,
				name: "Read",
				state: "completed",
				input: null,
				output: null,
			};
		}
		const items = agentChatTimelineItems([
			{ ...turn([...tools, row(3)]), state: "active" },
		]);
		expect(items).toHaveLength(2);
		expect(items[0]).toMatchObject({
			kind: "segment",
			segment: { kind: "tools", rows: tools },
		});
		// A running turn is still open: nothing closes it or offers a copy.
		expect(items.every((item) => !item.closes && !item.copyText)).toBe(true);
	});

	it("gives a quiet completed turn no footer and ends it on its last segment", () => {
		const source = { ...turn([row(1), row(2)]), workedMs: 59_000 };
		const items = agentChatTimelineItems([source]);
		expect(items.map((item) => item.kind)).toEqual(["segment", "segment"]);
		expect(items[0]).toMatchObject({ closes: false });
		expect(items[0]?.copyText).toBeUndefined();
		expect(items[1]).toMatchObject({
			closes: true,
			copyText: "Complete answer for copying",
		});
	});

	it("keeps a footer for a turn that did not complete, with its reason", () => {
		const source: AgentChatTurnBlock = {
			...turn([row(1)]),
			state: "failed",
			failureReason: "usage_limit",
			workedMs: null,
		};
		const items = agentChatTimelineItems([source]);
		expect(items).toHaveLength(2);
		expect(items[0]).toMatchObject({ closes: false });
		expect(items[1]).toEqual({
			kind: "footer",
			key: "footer:turn-span",
			note: {
				workedMs: null,
				outcome: { state: "failed", failureReason: "usage_limit" },
			},
			closes: true,
			copyText: "Complete answer for copying",
		});
	});

	it("leaves out rows the transcript never shows, so they leave no empty band", () => {
		const lazyStart = row(2);
		lazyStart.timeline.item.body = {
			type: "lifecycle",
			state: "session_ready",
			detail: null,
		};
		const queued = row(4);
		queued.timeline.item.body = { type: "queued_input", state: "queued" };
		const items = agentChatTimelineItems([
			{ ...turn([row(1), lazyStart, row(3)]), workedMs: null },
			{ kind: "row", key: queued.key, row: queued },
		]);
		expect(items.map((item) => item.key)).toEqual(["row:1", "row:3"]);
		expect(items[1]).toMatchObject({ closes: true });
	});

	it("closes standalone rows and copies nothing from them", () => {
		const items = agentChatTimelineItems([
			{ kind: "row", key: "standalone", row: row(1) },
		]);
		expect(items).toEqual([
			expect.objectContaining({ kind: "segment", closes: true, turn: null }),
		]);
		expect(items[0]?.copyText).toBeUndefined();
	});
});

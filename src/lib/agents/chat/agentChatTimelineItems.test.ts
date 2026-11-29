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
		expect(items).toHaveLength(1_000);
		expect(items.every((item) => item.turn === source)).toBe(true);
		const keys = new Set(items.map((item) => item.key));
		expect(keys.size).toBe(items.length);
	});

	it("lets a finished turn's last segment carry its footer instead of a row of its own", () => {
		const source = turn([row(1), row(2)]);
		const items = agentChatTimelineItems([source]);
		expect(
			items.map((item) => [item.key, item.closesTurn, item.gap]),
		).toEqual([
			["row:1", false, "row"],
			["row:2", true, "turn"],
		]);
	});

	it("keeps the footer of a finished turn that holds no rows", () => {
		const source = { ...turn([]), state: "failed" as const };
		expect(agentChatTimelineItems([source])).toEqual([
			{
				key: "footer:turn-span",
				segment: null,
				turn: source,
				closesTurn: true,
				gap: "turn",
			},
		]);
	});

	it("preserves message identity when prepend regroups a standalone row into a turn", () => {
		const retained = row(2);
		const before = agentChatTimelineItems([
			{ kind: "row", key: retained.key, row: retained, partial: true },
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
			segment: { kind: "tools", rows: tools },
		});
		expect(items.some((item) => item.closesTurn)).toBe(false);
		// The running turn's last row is followed by its live lines.
		expect(items.map((item) => item.gap)).toEqual(["row", "row"]);
	});

	it("groups rows whose turn the page does not hold, and keeps a notice apart", () => {
		const [message, firstTool, secondTool, answer, notice] = [
			row(1),
			row(2),
			row(3),
			row(4),
			row(5),
		];
		for (const tool of [firstTool!, secondTool!]) {
			tool.timeline.item.body = {
				type: "tool",
				toolCallId: tool.key,
				name: "Read",
				state: "completed",
				input: null,
				output: null,
			};
		}
		notice!.timeline.item.body = {
			type: "lifecycle",
			state: "session_exited",
			detail: null,
		};
		const block = (projected: AgentChatProjectedRow, partial: boolean) => ({
			kind: "row" as const,
			key: projected.key,
			row: projected,
			partial,
		});
		const items = agentChatTimelineItems([
			block(message!, true),
			block(firstTool!, true),
			block(secondTool!, true),
			block(answer!, true),
			block(notice!, false),
			block(row(6), true),
		]);
		expect(items.map((item) => [item.key, item.gap])).toEqual([
			["row:1", "row"],
			["tools:row:2", "row"],
			// The group's last row ends it like a turn.
			["row:4", "turn"],
			["row:5", "turn"],
			["row:6", "turn"],
		]);
	});
});

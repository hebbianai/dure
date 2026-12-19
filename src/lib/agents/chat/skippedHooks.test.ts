import { describe, expect, it } from "vitest";
import { projectAgentChatTranscript } from "@/lib/agents/chat/agentChatProjection";
import type {
	AgentTimelineItemBodyV1,
	AgentTimelineRowV1,
} from "@/lib/agents/chat/agentConversationTypes";
import {
	currentSkippedHooksRow,
	readSkippedHooks,
} from "@/lib/agents/chat/skippedHooks";

const STOP = { event: "Stop", source: "project", reason: "new" };

function evidence(
	value: unknown,
	kind = "hooks_skipped",
): AgentTimelineItemBodyV1 {
	return { type: "provider_evidence", namespace: "provider.codex", kind, value };
}

function row(
	sequence: number,
	body: AgentTimelineItemBodyV1,
): AgentTimelineRowV1 {
	return {
		cursor: { epoch: "timeline-1", sequence },
		item: {
			itemId: `item-${sequence}`,
			turnId: null,
			clientMessageId: null,
			providerMessageId: null,
			body,
			createdAtMs: sequence,
		},
	};
}

const skipped = (sequence: number, ...hooks: unknown[]) =>
	row(sequence, evidence({ count: hooks.length, hooks }));

describe("hooks a provider skips", () => {
	it("reads only its own evidence, and a source it doesn't know", () => {
		expect(readSkippedHooks(evidence({ count: 1, hooks: [STOP] }))).toEqual({
			count: 1,
			hooks: [STOP],
		});
		expect(
			readSkippedHooks(
				evidence({
					count: 4,
					hooks: [
						{ ...STOP, source: "organization" },
						{ ...STOP, reason: "expired" },
						{ source: "user", reason: "new" },
						null,
					],
				}),
			),
		).toEqual({ count: 4, hooks: [{ ...STOP, source: "other" }] });
		for (const unread of [
			evidence({ count: 1, hooks: [STOP] }, "prompt_state"),
			evidence({ hooks: [STOP] }),
			evidence({ count: 1 }),
			evidence(null),
			{ type: "error", code: "x", message: "hooks_skipped" } as const,
		])
			expect(readSkippedHooks(unread)).toBeUndefined();
	});

	it("shows what is true now: the newest row, and none once all are approved", () => {
		const first = skipped(1, STOP);
		const second = skipped(3, STOP, { ...STOP, event: "SessionStart" });
		const other = row(4, evidence({ models: [] }, "provider_catalog"));
		expect(currentSkippedHooksRow([first, second, other])).toBe(second);
		expect(currentSkippedHooksRow([first, second, skipped(5)])).toBeUndefined();
		expect(currentSkippedHooksRow([other])).toBeUndefined();
	});

	it("never splits the turn it came in, also when that began above the page", () => {
		const of = (sequence: number, body: AgentTimelineItemBodyV1) => {
			const made = row(sequence, body);
			made.item.turnId = "turn-1";
			return made;
		};
		const state = (sequence: number, state: "turn_started" | "turn_completed") =>
			of(sequence, { type: "lifecycle", state, detail: null });
		const said = (sequence: number) =>
			of(sequence, { type: "message", role: "assistant", markdown: "Done." });
		const rows = [
			state(1, "turn_started"),
			said(2),
			skipped(3, STOP),
			said(4),
			state(5, "turn_completed"),
		];
		for (const loaded of [rows, rows.slice(1)]) {
			const [hooks, turn, ...more] = projectAgentChatTranscript(loaded);
			expect(more).toEqual([]);
			expect(
				hooks?.kind === "row" && [
					hooks.row.timeline.cursor.sequence,
					hooks.partial,
				],
			).toEqual([3, false]);
			expect(
				turn?.kind === "turn" &&
					turn.rows.map((each) => each.timeline.cursor.sequence),
			).toEqual([2, 4]);
		}
	});

	it("stands as a row of its own where the provider started, outside any turn", () => {
		const message = (sequence: number) =>
			row(sequence, { type: "message", role: "assistant", markdown: "Done." });
		const blocks = projectAgentChatTranscript([
			skipped(1, STOP),
			row(2, { type: "lifecycle", state: "session_exited", detail: null }),
			skipped(3, STOP, STOP),
			row(4, evidence({}, "unknown_kind")),
			message(5),
		]);
		expect(
			blocks.map(
				(block) =>
					block.kind === "row" && [
						block.row.timeline.cursor.sequence,
						block.partial,
					],
			),
		).toEqual([
			[3, false],
			[5, true],
		]);
	});
});

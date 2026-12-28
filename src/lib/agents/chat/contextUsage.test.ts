import { describe, expect, it } from "vitest";
import vectors from "../../../../crates/dure-app/phone-hub/testdata/context-usage-v1.json";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";
import { projectAgentChatTranscript } from "./agentChatProjection";
import type { AgentTimelineItemBodyV1 } from "./agentConversationTypes";
import { contextUsage } from "./contextUsage";

function evidence(
	value: unknown,
	kind = "context_usage",
	provider = "codex",
): AgentTimelineItemBodyV1 {
	return {
		type: "provider_evidence",
		namespace: `provider.${provider}`,
		kind,
		value,
	};
}

function conversation(...bodies: AgentTimelineItemBodyV1[]) {
	const session = chatComposerSessionFixture("codex");
	const page = session.page!;
	const first = page.rows[0]!;
	page.rows = bodies.map((body, index) => ({
		cursor: { ...first.cursor, sequence: index + 1 },
		item: { ...first.item, itemId: String(index), body },
	}));
	return { ...session, page };
}

const valid = { usedTokens: 124_000, capacityTokens: 200_000, model: "sol" };
const reading = evidence(valid);

describe("context usage", () => {
	it.each(vectors)("matches the phone for $usedTokens of $capacityTokens", ({ usedTokens, capacityTokens, expected }) => {
		const usage = contextUsage(conversation(evidence({ usedTokens, capacityTokens })));
		if (expected) expect(usage).toMatchObject(expected);
		else expect(usage).toBeUndefined();
	});

	it("carries context usage over consecutive pages but drops it across a gap", () => {
		const other = evidence({}, "prompt_state");
		const tail = (first: number, ...items: AgentTimelineItemBodyV1[]) => {
			const session = conversation(...items);
			for (const row of session.page.rows) row.cursor.sequence += first - 1;
			session.page.finalCursor = session.page.rows[items.length - 1]!.cursor;
			return session;
		};
		const initial = contextUsage(tail(1, reading, other));
		const overlap = contextUsage(tail(2, other, other), undefined, initial);
		expect(overlap?.percent).toBe(62);
		const adjacent = contextUsage(tail(4, other, other), undefined, overlap);
		expect(adjacent?.percent).toBe(62);
		// Sequence 6 could have held a compaction during a disconnect.
		expect(contextUsage(tail(7, other), undefined, adjacent)).toBeUndefined();
		expect(
			contextUsage(tail(7, other, reading), undefined, adjacent)?.percent,
		).toBe(62);
	});

	it("clamps the ring, warns only from 80 percent and never adds a transcript row", () => {
		for (const [usedTokens, percent, warning] of [
			[0, 0, false],
			[124_000, 62, false],
			[159_999, 80, false],
			[160_000, 80, true],
			[201_000, 100, true],
		] as const) {
			const chat = conversation(reading, evidence({ ...valid, usedTokens }));
			expect(contextUsage(chat)).toMatchObject({ percent, warning });
			expect(projectAgentChatTranscript(chat.page.rows)).toEqual([]);
		}
	});

	it("keeps context usage while the conversation rests and wakes", () => {
		const exit = {
			type: "lifecycle",
			state: "session_exited",
			detail: null,
		} as const;
		const ready = {
			type: "lifecycle",
			state: "session_ready",
			detail: null,
		} as const;
		expect(contextUsage(conversation(reading, exit))?.percent).toBe(62);
		expect(contextUsage(conversation(reading, exit, ready))?.percent).toBe(62);
	});

	it("drops a reading across compaction, a model change or a history boundary", () => {
		for (const boundary of [
			{ type: "conversation_summary", markdown: "" } as const,
			evidence({}, "conversation_summary"),
			evidence({ model: "luna", phase: "started" }, "turn_settings"),
			evidence({ model: "luna", phase: "ran" }, "turn_settings"),
			evidence({ model: "luna" }, "provider_session_initialized"),
			{
				type: "history_boundary",
				reason: "provider_replay_gap",
				requestedAfterProviderSequence: 2,
				droppedThroughProviderSequence: 5,
			} as const,
		]) {
			expect(contextUsage(conversation(reading, boundary))).toBeUndefined();
			expect(
				contextUsage(
					conversation(
						reading,
						boundary,
						evidence({ ...valid, model: "luna" }),
					),
				),
			).toMatchObject({ percent: 62 });
		}
		expect(
			contextUsage(
				conversation(
					reading,
					evidence({ phase: "ran", model: "sol" }, "turn_settings"),
				),
			),
		).toMatchObject({ percent: 62 });
	});

	it("uses the reported turn model when Codex omits it from the token update", () => {
		const settings = (model: string) =>
			evidence({ model, phase: "ran" }, "turn_settings");
		const usage = evidence({ usedTokens: 2, capacityTokens: 10 });
		expect(
			contextUsage(conversation(settings("sol"), usage, settings("sol")))
				?.percent,
		).toBe(20);
		expect(
			contextUsage(conversation(settings("sol"), usage, settings("luna"))),
		).toBeUndefined();
	});

	it("keeps a Claude context reading when session_turn_settings names the same model by alias or [1m] (#2718)", () => {
		const claudeCatalog = {
			lastSequence: 5,
			models: [
				{
					value: "opus",
					resolvedModel: "claude-opus-5-5[1m]",
					displayName: "Opus",
					supportsEffort: true,
					supportedEffortLevels: ["high"],
				},
				{
					value: "sonnet",
					resolvedModel: "claude-sonnet-5-6",
					displayName: "Sonnet",
					supportsEffort: true,
					supportedEffortLevels: ["high"],
				},
			],
		};
		const claudeUsage1m = evidence(
			{ usedTokens: 62_000, capacityTokens: 1_000_000, model: "claude-opus-5-5[1m]" },
			"context_usage",
			"claude",
		);
		const claudeChat = (...items: Parameters<typeof conversation>) => {
			const chat = conversation(...items);
			chat.page.binding.providerId = "claude";
			return chat;
		};
		expect(
			contextUsage(
				claudeChat(
					claudeUsage1m,
					evidence({ phase: "ran", model: "opus" }, "session_turn_settings", "claude"),
				),
				undefined,
				undefined,
				claudeCatalog,
			)?.percent,
		).toBe(6);
		expect(
			contextUsage(
				claudeChat(
					claudeUsage1m,
					evidence({ phase: "ran", model: "opus[1m]" }, "session_turn_settings", "claude"),
				),
				undefined,
				undefined,
				claudeCatalog,
			)?.percent,
		).toBe(6);
		// Switching from 1M to 200k drops the stale 1M context reading.
		expect(
			contextUsage(
				claudeChat(
					claudeUsage1m,
					evidence({ phase: "ran", model: "claude-opus-5-5" }, "session_turn_settings", "claude"),
				),
				undefined,
				undefined,
				claudeCatalog,
			),
		).toBeUndefined();
		expect(
			contextUsage(
				claudeChat(
					claudeUsage1m,
					evidence({ phase: "ran", model: "sonnet" }, "session_turn_settings", "claude"),
				),
				undefined,
				undefined,
				claudeCatalog,
			),
		).toBeUndefined();
	});

	it("ignores other providers, account readings and malformed or missing numbers", () => {
		expect(contextUsage(conversation())).toBeUndefined();
		expect(
			contextUsage(conversation(evidence(valid, "usage_limit_reset"))),
		).toBeUndefined();
		for (const provider of ["claude", "acp"]) {
			const chat = conversation(evidence(valid, "context_usage", provider));
			expect(contextUsage(chat)).toBeUndefined();
			chat.page.binding.providerId = provider;
			expect(contextUsage(chat)?.percent).toBe(
				provider === "claude" ? 62 : undefined,
			);
		}
		for (const bad of [
			null,
			{},
			[],
			{ ...valid, usedTokens: -1 },
			{ ...valid, model: 1 },
			{ ...valid, capacityTokens: 0 },
			{ ...valid, capacityTokens: "200000" },
			{ ...valid, usedTokens: NaN },
			{ ...valid, usedTokens: 0.1 },
		]) {
			expect(
				contextUsage(conversation(reading, evidence(bad))),
			).toBeUndefined();
		}
	});
});

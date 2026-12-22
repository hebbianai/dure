import { describe, expect, it } from "vitest";
import type {
	AgentInteractionBindingV1,
	AgentTimelineItemBodyV1,
	AgentTimelineRowV1,
} from "@/lib/agents/chat/agentConversationContract";
import {
	CONTEXT_USAGE_EVIDENCE_KIND,
	formatContextTokens,
	formatConversationContextLabel,
	observedContextUsage,
} from "@/lib/agents/chat/contextUsage";

function binding(
	agentId: string,
	interactionSessionId: string,
	providerId = "claude",
): AgentInteractionBindingV1 {
	return {
		schemaVersion: 1,
		interactionSessionId,
		agentId,
		providerId,
		executionProfile: {
			kind: "credential_reference",
			reference_id: "shared-account",
			credential_generation: "gen-1",
		},
		providerConversationRef: `conv-${interactionSessionId}`,
		runtime: {
			runtimeGeneration: "rt-1",
			providerEpoch: "epoch-1",
		},
		timelineEpoch: "tl-1",
		bindingRevision: 1,
		historyComplete: true,
		createdAtMs: 1_000,
		updatedAtMs: 1_000,
	};
}

function row(
	sequence: number,
	body: AgentTimelineItemBodyV1,
	createdAtMs = sequence * 1_000,
): AgentTimelineRowV1 {
	return {
		cursor: { epoch: "tl-1", sequence },
		item: {
			itemId: `item-${sequence}`,
			turnId: null,
			clientMessageId: null,
			providerMessageId: null,
			body,
			createdAtMs,
		},
	};
}

function usageRow(
	sequence: number,
	value: Record<string, unknown>,
	namespace = "provider.claude",
): AgentTimelineRowV1 {
	return row(sequence, {
		type: "provider_evidence",
		namespace,
		kind: CONTEXT_USAGE_EVIDENCE_KIND,
		value,
	});
}

describe("observedContextUsage", () => {
	it("returns null when no runtime context_usage evidence exists, regardless of transcript length", () => {
		const rows = Array.from({ length: 20 }, (_, index) =>
			row(index + 1, {
				type: "message",
				role: index % 2 === 0 ? "user" : "assistant",
				markdown: "a".repeat(5_000),
			}),
		);
		expect(
			observedContextUsage({
				page: { binding: binding("agent-a", "sess-a"), rows },
				draftIdentity: { agentId: "agent-a", interactionSessionId: "sess-a" },
			}),
		).toBeNull();
	});

	it("returns authoritative usage, capacity, remaining space and tone", () => {
		const normal = observedContextUsage({
			page: {
				binding: binding("agent-a", "sess-a"),
				rows: [
					usageRow(1, {
						usedTokens: 84_000,
						capacityTokens: 200_000,
						model: "claude-opus-4-6",
					}),
				],
			},
			draftIdentity: { agentId: "agent-a", interactionSessionId: "sess-a" },
		});
		expect(normal).toEqual({
			status: "available",
			usedTokens: 84_000,
			capacityTokens: 200_000,
			remainingTokens: 116_000,
			usedPercent: 42,
			remainingPercent: 58,
			overCapacity: false,
			tone: "normal",
			model: "claude-opus-4-6",
			observedAtMs: 1_000,
		});

		const nearFull = observedContextUsage({
			page: {
				binding: binding("agent-a", "sess-a"),
				rows: [
					usageRow(2, {
						usedTokens: 199_900,
						capacityTokens: 200_000,
					}),
				],
			},
			draftIdentity: { agentId: "agent-a", interactionSessionId: "sess-a" },
		});
		expect(nearFull).toMatchObject({
			status: "available",
			remainingTokens: 100,
			usedPercent: 99,
			remainingPercent: 1,
			overCapacity: false,
			tone: "danger",
		});

		const over = observedContextUsage({
			page: {
				binding: binding("agent-a", "sess-a"),
				rows: [
					usageRow(3, {
						usedTokens: 205_000,
						capacityTokens: 200_000,
					}),
				],
			},
			draftIdentity: { agentId: "agent-a", interactionSessionId: "sess-a" },
		});
		expect(over).toMatchObject({
			status: "available",
			remainingTokens: 0,
			usedPercent: 100,
			remainingPercent: 0,
			overCapacity: true,
			tone: "danger",
		});
	});

	it("never shows another conversation's reading when binding does not match draftIdentity", () => {
		const pageA = {
			binding: binding("agent-a", "sess-a"),
			rows: [usageRow(1, { usedTokens: 150_000, capacityTokens: 200_000 })],
		};
		expect(
			observedContextUsage({
				page: pageA,
				draftIdentity: { agentId: "agent-b", interactionSessionId: "sess-b" },
			}),
		).toBeNull();
		expect(
			observedContextUsage({
				page: pageA,
				draftIdentity: { agentId: "agent-a", interactionSessionId: "sess-next" },
			}),
		).toBeNull();
	});

	it("keeps readings independent for two agents sharing the same account", () => {
		const readingA = observedContextUsage({
			page: {
				binding: binding("agent-a", "sess-a"),
				rows: [usageRow(1, { usedTokens: 20_000, capacityTokens: 200_000 })],
			},
			draftIdentity: { agentId: "agent-a", interactionSessionId: "sess-a" },
		});
		const readingB = observedContextUsage({
			page: {
				binding: binding("agent-b", "sess-b"),
				rows: [usageRow(1, { usedTokens: 170_000, capacityTokens: 200_000 })],
			},
			draftIdentity: { agentId: "agent-b", interactionSessionId: "sess-b" },
		});
		expect(readingA).toMatchObject({ status: "available", usedPercent: 10, tone: "normal" });
		expect(readingB).toMatchObject({ status: "available", usedPercent: 85, tone: "high" });
	});

	it("ignores malformed or zero-capacity readings", () => {
		for (const bad of [
			{ usedTokens: -1, capacityTokens: 200_000 },
			{ usedTokens: 1_000, capacityTokens: 0 },
			{ usedTokens: 1_000, capacityTokens: -10 },
			{ usedTokens: 1.5, capacityTokens: 200_000 },
			{ usedTokens: "1000", capacityTokens: 200_000 },
			{ capacityTokens: 200_000 },
		]) {
			expect(
				observedContextUsage({
					page: {
						binding: binding("agent-a", "sess-a"),
						rows: [usageRow(1, bad)],
					},
					draftIdentity: { agentId: "agent-a", interactionSessionId: "sess-a" },
				}),
			).toBeNull();
		}
	});

	it("marks the reading stale after summarization and refreshes on a newer observation", () => {
		const b = binding("agent-a", "sess-a");
		const identity = { agentId: "agent-a", interactionSessionId: "sess-a" };
		const before = [
			usageRow(1, { usedTokens: 176_000, capacityTokens: 200_000 }),
			row(2, {
				type: "conversation_summary",
				markdown: "Summary of earlier turns",
				trigger: "manual",
			}),
		];
		expect(observedContextUsage({ page: { binding: b, rows: before }, draftIdentity: identity }))
			.toEqual({ status: "stale", reason: "summarized" });

		const after = [
			...before,
			usageRow(3, { usedTokens: 24_000, capacityTokens: 200_000 }),
		];
		expect(observedContextUsage({ page: { binding: b, rows: after }, draftIdentity: identity }))
			.toMatchObject({
				status: "available",
				usedTokens: 24_000,
				capacityTokens: 200_000,
				usedPercent: 12,
			});

		// Unnormalized conversation_summary provider_evidence also marks older readings stale.
		const unnormalizedSummary = [
			usageRow(1, { usedTokens: 176_000, capacityTokens: 200_000 }),
			row(2, {
				type: "provider_evidence",
				namespace: "provider.claude",
				kind: "conversation_summary",
				value: { markdown: "Summary" },
			}),
		];
		expect(
			observedContextUsage({
				page: { binding: b, rows: unnormalizedSummary },
				draftIdentity: identity,
			}),
		).toEqual({ status: "stale", reason: "summarized" });
	});

	it("marks the reading stale after a model change and keeps Codex turn-end confirmations fresh", () => {
		const b = binding("agent-a", "sess-a", "codex");
		const identity = { agentId: "agent-a", interactionSessionId: "sess-a" };
		// Normal Codex turn: turn_settings(ran) after context_usage confirms the same model.
		const codexSameModel = [
			row(1, {
				type: "provider_evidence",
				namespace: "provider.codex",
				kind: "turn_settings",
				value: { phase: "ran", model: "gpt-5.4", effort: "high" },
			}),
			usageRow(2, { usedTokens: 60_000, capacityTokens: 200_000 }, "provider.codex"),
			row(3, {
				type: "provider_evidence",
				namespace: "provider.codex",
				kind: "turn_settings",
				value: { phase: "ran", model: "gpt-5.4", effort: "high" },
			}),
		];
		expect(
			observedContextUsage({
				page: { binding: b, rows: codexSameModel },
				draftIdentity: identity,
			}),
		).toMatchObject({ status: "available", usedPercent: 30, model: "gpt-5.4" });

		// In-place model switch starts next turn with a new model before a new reading arrives.
		const codexSwitching = [
			...codexSameModel,
			row(4, {
				type: "provider_evidence",
				namespace: "provider.codex",
				kind: "turn_settings",
				value: { phase: "started", model: "gpt-5.5", effort: "high" },
			}),
		];
		expect(
			observedContextUsage({
				page: { binding: b, rows: codexSwitching },
				draftIdentity: identity,
			}),
		).toEqual({ status: "stale", reason: "model_changed" });

		// New reading after the new model's turn refreshes with the new window.
		const codexRefreshed = [
			...codexSwitching,
			usageRow(5, { usedTokens: 64_000, capacityTokens: 400_000 }, "provider.codex"),
			row(6, {
				type: "provider_evidence",
				namespace: "provider.codex",
				kind: "turn_settings",
				value: { phase: "ran", model: "gpt-5.5", effort: "high" },
			}),
		];
		expect(
			observedContextUsage({
				page: { binding: b, rows: codexRefreshed },
				draftIdentity: identity,
			}),
		).toMatchObject({
			status: "available",
			usedTokens: 64_000,
			capacityTokens: 400_000,
			usedPercent: 16,
			model: "gpt-5.5",
		});

		// Claude runtime restart onto a different model invalidates the previous reading.
		const claudeRestarted = [
			usageRow(1, {
				usedTokens: 100_000,
				capacityTokens: 200_000,
				model: "claude-sonnet-4-6",
			}),
			row(2, {
				type: "provider_evidence",
				namespace: "provider.claude",
				kind: "provider_session_initialized",
				value: { model: "claude-opus-4-6", permissionMode: "default" },
			}),
		];
		expect(
			observedContextUsage({
				page: { binding: binding("agent-c", "sess-c"), rows: claudeRestarted },
				draftIdentity: { agentId: "agent-c", interactionSessionId: "sess-c" },
			}),
		).toEqual({ status: "stale", reason: "model_changed" });
	});
});

describe("formatContextTokens", () => {
	it("formats token counts cleanly without 1000k rounding artifacts", () => {
		expect(formatContextTokens(0)).toBe("0");
		expect(formatContextTokens(950)).toBe("950");
		expect(formatContextTokens(1_000)).toBe("1k");
		expect(formatContextTokens(1_500)).toBe("1.5k");
		expect(formatContextTokens(42_500)).toBe("43k");
		expect(formatContextTokens(200_000)).toBe("200k");
		expect(formatContextTokens(999_500)).toBe("1M");
		expect(formatContextTokens(1_250_000)).toBe("1.3M");
	});
});

describe("formatConversationContextLabel", () => {
	it("identifies the conversation without duplicating identical names", () => {
		expect(formatConversationContextLabel("auth-fix", "Fix token refresh")).toBe(
			"auth-fix · Fix token refresh",
		);
		expect(formatConversationContextLabel("auth-fix", "auth-fix")).toBe("auth-fix");
		expect(formatConversationContextLabel("auth-fix", null)).toBe("auth-fix");
		expect(formatConversationContextLabel(undefined, "Fix token refresh")).toBe(
			"Fix token refresh",
		);
		expect(formatConversationContextLabel(undefined, null)).toBeNull();
	});
});

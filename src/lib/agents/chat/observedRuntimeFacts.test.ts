import { describe, expect, it } from "vitest";
import type { AgentTimelinePageV1 } from "@/lib/agents/chat/agentConversationContract";
import {
	observedConversationActivity,
	observedConversationTitle,
	observedProviderCatalog,
	observedProviderExit,
	observedSessionInit,
	observedWaitingPrompts,
} from "@/lib/agents/chat/observedRuntimeFacts";

describe("observedProviderExit", () => {
	const lifecycle = (
		itemId: string,
		sequence: number,
		state: "session_ready" | "session_exited" | "turn_failed",
		detail: string | null = null,
	): AgentTimelinePageV1["rows"][number] => ({
		cursor: { epoch: "timeline-1", sequence },
		item: {
			itemId,
			turnId: null,
			clientMessageId: null,
			providerMessageId: null,
			createdAtMs: sequence,
			body: { type: "lifecycle", state, detail },
		},
	});

	it("reports the exit when it is the newest session row, with how it ended", () => {
		expect(
			observedProviderExit(
				page([
					lifecycle("ready", 1, "session_ready"),
					lifecycle("exit", 2, "session_exited", '{"code":143,"signal":null}'),
					lifecycle("failed", 3, "turn_failed", "query_exited_during_turn"),
				]),
			),
		).toEqual({ itemId: "exit", reason: "exit 143" });
		expect(
			observedProviderExit(
				page([lifecycle("exit", 1, "session_exited", '{"code":0,"signal":null}')]),
			),
		).toEqual({ itemId: "exit", reason: null });
	});

	it("ends the episode at a later ready and says nothing without session rows", () => {
		expect(
			observedProviderExit(
				page([
					lifecycle("exit", 1, "session_exited", '{"code":143,"signal":null}'),
					lifecycle("ready", 2, "session_ready"),
				]),
			),
		).toBeUndefined();
		expect(
			observedProviderExit(page([lifecycle("failed", 1, "turn_failed")])),
		).toBeUndefined();
		expect(observedProviderExit(undefined)).toBeUndefined();
	});
});

describe("observedConversationActivity", () => {
	it("does not count attach time or provider metadata as work", () => {
		const snapshot = page([
			evidence("init", 100, "provider_session_initialized", {}),
			evidence("title", 200, "conversation_title", { title: "Renamed" }),
			{ cursor: { epoch: "timeline-1", sequence: 3 }, item: {
				itemId: "ready", turnId: null, clientMessageId: null,
				providerMessageId: null, createdAtMs: 250,
				body: { type: "lifecycle", state: "session_ready", detail: null },
			} },
		]);
		snapshot.binding.createdAtMs = 300;
		expect(observedConversationActivity(snapshot).at).toBeUndefined();
	});

	it("uses durable and streaming provider timestamps with the latest prompt", () => {
		const snapshot = page([{
			cursor: { epoch: "timeline-1", sequence: 1 },
			item: { itemId: "prompt", turnId: "turn", clientMessageId: null,
				providerMessageId: null, createdAtMs: 100,
				body: { type: "message", role: "user", markdown: "Review this" } },
		}]);
		expect(observedConversationActivity(snapshot)).toEqual({ text: "Review this", at: 100 });
		snapshot.liveText = [{ streamId: "stream", itemId: "answer", kind: "assistant",
			text: "Reviewing", turnId: "turn", clientMessageId: null,
			providerMessageId: "response", updatedAtMs: 200 }];
		expect(observedConversationActivity(snapshot)).toEqual({ text: "Review this", at: 200 });
	});
});

function page(rows: AgentTimelinePageV1["rows"]): AgentTimelinePageV1 {
	return {
		binding: {
			schemaVersion: 1,
			interactionSessionId: "interaction-1",
			agentId: "agent-1",
			providerId: "claude",
			executionProfile: { kind: "provider_default" },
			providerConversationRef: null,
			runtime: { runtimeGeneration: "runtime-1", providerEpoch: "query-1" },
			timelineEpoch: "timeline-1",
			bindingRevision: 1,
			historyComplete: true,
			createdAtMs: 1,
			updatedAtMs: 1,
		},
		rows,
		liveText: [],
		pendingRequests: [],
		activeTurn: null,
		recovery: null,
		latestFailure: null,
		goal: null,
		finalCursor: { epoch: "timeline-1", sequence: rows.length },
		hasMore: false,
	};
}

function evidence(
	itemId: string,
	sequence: number,
	kind: string,
	value: unknown,
): AgentTimelinePageV1["rows"][number] {
	return {
		cursor: { epoch: "timeline-1", sequence },
		item: {
			itemId,
			turnId: null,
			clientMessageId: null,
			providerMessageId: null,
			body: {
				type: "provider_evidence",
				namespace: "provider.claude",
				kind,
				value,
			},
			createdAtMs: sequence,
		},
	};
}

describe("observedSessionInit", () => {
	it("reads the newest session-initialized report", () => {
		expect(
			observedSessionInit(
				page([
					evidence("init-1", 1, "provider_session_initialized", {
						model: "claude-opus-4-6",
						permissionMode: "default",
					}),
					evidence("init-2", 2, "provider_session_initialized", {
						model: "claude-fable-5",
						permissionMode: "bypassPermissions",
					}),
				]),
			),
		).toEqual({ model: "claude-fable-5", permissionMode: "bypassPermissions" });
	});

	it("never guesses from other evidence or malformed payloads", () => {
		expect(
			observedSessionInit(
				page([
					evidence("other", 1, "command_lifecycle", { model: "nope" }),
					evidence("bad", 2, "provider_session_initialized", "not object"),
				]),
			),
		).toEqual({ model: null, permissionMode: null });
		expect(observedSessionInit(undefined)).toEqual({
			model: null,
			permissionMode: null,
		});
	});
});

describe("observedProviderCatalog", () => {
	it("parses the newest provider catalog and drops malformed entries", () => {
		expect(
			observedProviderCatalog(
				page([
					evidence("catalog-1", 1, "provider_catalog", {
						models: [{ value: "opus", displayName: "Opus" }],
					}),
					evidence("catalog-2", 2, "provider_catalog", {
						models: [
							{
								value: "fable",
								resolvedModel: "claude-fable-5",
								displayName: "Fable",
								supportsEffort: true,
								supportedEffortLevels: ["xhigh", 7, "max"],
							},
							{ displayName: "no value" },
						],
					}),
				]),
			),
		).toEqual([
			{
				value: "fable",
				resolvedModel: "claude-fable-5",
				displayName: "Fable",
				supportsEffort: true,
				supportedEffortLevels: ["xhigh", "max"],
			},
		]);
	});

	it("distinguishes missing evidence from an authoritative empty catalog", () => {
		expect(observedProviderCatalog(undefined)).toBeNull();
		expect(
			observedProviderCatalog(
				page([evidence("other", 1, "provider_event", { type: "system" })]),
			),
		).toBeNull();
		expect(
			observedProviderCatalog(
				page([evidence("empty", 1, "provider_catalog", { models: [] })]),
			),
		).toEqual([]);
	});

	it("reads the newest provider-reported conversation title", () => {
		expect(
			observedConversationTitle(
				page([
					evidence("title-1", 1, "conversation_title", { title: "Old title" }),
					evidence("title-2", 2, "conversation_title", { title: "Ship steering" }),
				]),
			),
		).toBe("Ship steering");
		expect(observedConversationTitle(undefined)).toBeNull();
		expect(
			observedConversationTitle(
				page([evidence("blank", 1, "conversation_title", { title: "  " })]),
			),
		).toBeNull();
	});
});

describe("observedWaitingPrompts", () => {
	const ACTIVE = { turnId: "turn-2", clientMessageId: "prompt-2" };
	const prompt = (
		clientMessageId: string,
		sequence: number,
		turnId: string,
	): AgentTimelinePageV1["rows"][number] => ({
		cursor: { epoch: "timeline-1", sequence },
		item: {
			itemId: `user-${clientMessageId}`,
			turnId,
			clientMessageId,
			providerMessageId: null,
			body: { type: "message", role: "user", markdown: clientMessageId },
			createdAtMs: sequence,
		},
	});
	const held = (
		clientMessageId: string,
		sequence: number,
		state: string,
	): AgentTimelinePageV1["rows"][number] => {
		const row = evidence(`state-${sequence}`, sequence, "prompt_state", {
			state,
		});
		return { ...row, item: { ...row.item, clientMessageId } };
	};
	const waiting = (
		rows: AgentTimelinePageV1["rows"],
		activeTurn: AgentTimelinePageV1["activeTurn"] = ACTIVE,
	) => [...observedWaitingPrompts({ ...page(rows), activeTurn })];

	it("names each prompt of the running turn the provider still holds", () => {
		const rows = [
			prompt("prompt-2", 1, "turn-2"),
			held("prompt-2", 2, "waiting"),
			prompt("steer-3", 3, "turn-2"),
			held("steer-3", 4, "waiting"),
		];
		expect(waiting(rows)).toEqual(["prompt-2", "steer-3"]);
		// The turn's own prompt reads as waiting even when its message has
		// scrolled above the loaded rows.
		expect(waiting([held("prompt-2", 9, "waiting")])).toEqual(["prompt-2"]);
	});

	it("stops once the provider takes a prompt up or drops it", () => {
		expect(
			waiting([
				prompt("prompt-2", 1, "turn-2"),
				held("prompt-2", 2, "waiting"),
				prompt("steer-3", 3, "turn-2"),
				held("steer-3", 4, "waiting"),
				held("prompt-2", 5, "started"),
				held("steer-3", 6, "canceled"),
			]),
		).toEqual([]);
	});

	it("says nothing without a running turn, for an earlier turn, or without evidence", () => {
		const rows = [
			prompt("steer-1", 1, "turn-1"),
			held("steer-1", 2, "waiting"),
			prompt("prompt-2", 3, "turn-2"),
		];
		expect(waiting(rows)).toEqual([]);
		expect(
			waiting(
				[prompt("prompt-2", 1, "turn-2"), held("prompt-2", 2, "waiting")],
				null,
			),
		).toEqual([]);
		// A provider that reports no take-up leaves every prompt as it was.
		expect(waiting([prompt("prompt-2", 1, "turn-2")])).toEqual([]);
	});
});

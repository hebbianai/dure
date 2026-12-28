import { describe, expect, it } from "vitest";
import type { AgentTimelinePageV1 } from "@/lib/agents/chat/agentConversationContract";
import {
	observedCloudTurnUnconfirmed,
	observedConversationActivity,
	observedConversationTitle,
	observedProviderCatalog,
	observedProviderExit,
	observedSessionInit,
	observedTurnCompleted,
	observedTurnSettings,
	reduceObservedTurnSettings,
} from "@/lib/agents/chat/observedRuntimeFacts";
import cloudTurnVectors from "../../../../crates/dure-app/testdata/cloud-turn-unconfirmed-v1.json";

describe("observedProviderExit", () => {
	const lifecycle = (
		itemId: string,
		sequence: number,
		state: import("./agentConversationTypes").AgentTimelineLifecycleStateV1,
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

	it("distinguishes a completed turn from an earlier success before an interruption or lost contact", () => {
		const completed = lifecycle("done", 1, "turn_completed");
		const snapshot = page([completed]);
		expect(observedTurnCompleted(snapshot)).toBe(true);
		snapshot.place = { kind: "cloud" };
		snapshot.binding.providerId = "codex";
		expect(observedTurnCompleted(snapshot)).toBe(true);
		for (const state of ["turn_failed", "turn_started"] as const) {
			expect(observedTurnCompleted(page([completed, lifecycle("next", 2, state)]))).toBe(false);
		}
		expect(observedTurnCompleted(page([completed, lifecycle("next", 2, "turn_canceled")]))).toBe("stopped");
		// Also in a cloud that reports itself: only what it confirms counts.
		const sent = lifecycle("sent", 1, "turn_started");
		sent.item.body = { type: "provider_evidence", namespace: "antigravity", kind: "cloud_delivery", value: { delivery: "stop_requested" } };
		const cloud = page([sent, lifecycle("end", 2, "turn_canceled")]
			.map((row) => ({ ...row, item: { ...row.item, turnId: "turn" } })));
		cloud.place = { kind: "cloud" };
		cloud.binding.providerId = "antigravity";
		expect(observedTurnCompleted(cloud)).toBe(false);
		cloud.binding.providerConversationRef = "conversation";
		expect(observedTurnCompleted(cloud)).toBe("stopped");
		const ready = lifecycle("ready", 3, "session_ready");
		const exit = lifecycle("exit", 2, "session_exited");
		expect(observedTurnCompleted(page([completed, exit, ready]))).toBe(true);
		expect(observedTurnCompleted(page([completed, lifecycle("cut", 2, "turn_started"), ready]))).toBe(false);
		const lost = lifecycle("lost", 2, "session_exited", JSON.stringify({
			kind: "codex_cloud_contact_lost", reason: "offline", cause: "timeout",
		}));
		expect(observedTurnCompleted({ ...snapshot, rows: [completed, lost, ready] })).toBe(false);
		expect(observedTurnCompleted({ ...snapshot, activeTurn: { turnId: "next", clientMessageId: "msg" } })).toBe(false);
		expect(observedTurnCompleted({ ...snapshot, queuedInputs: {
			interactionSessionId: "interaction-1", inputs: [{ clientMessageId: "msg", sequence: 1, preview: "Go" }], nextAfter: null,
		} })).toBe(false);
		expect(observedTurnCompleted(page([ready]))).toBeUndefined();
		expect(observedTurnCompleted(page([]))).toBeUndefined();
	});

	it("keeps a background command until its own tool call ends, even after a turn completes", () => {
		const command = (toolCallId: string, state: "running" | "completed", seq: number) => {
			const row = lifecycle(`tool-${seq}`, seq, "turn_started");
			row.item.body = { type: "tool", toolCallId, state, name: "commandExecution", input: null, output: null };
			return row;
		};
		const rows = [command("build", "running", 1), lifecycle("done", 2, "turn_completed"),
			command("other", "completed", 3)];
		expect(observedTurnCompleted(page(rows))).toBeUndefined();
		expect(observedTurnCompleted(page([...rows, command("build", "completed", 4)]))).toBe(true);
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

	it("says until when the backend holds a session whose starts kept failing", () => {
		expect(
			observedProviderExit(
				page([
					lifecycle("exit", 1_000, "session_exited", '{"reason":"runtime_start_failed"}'),
				]),
			),
		).toEqual({
			itemId: "exit",
			reason: "runtime_start_failed",
			heldUntilMs: 1_000 + 30 * 60 * 1000,
		});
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

describe("observedCloudTurnUnconfirmed", () => {
	it.each(cloudTurnVectors.cases)("reads the shared case: $case", (test) => {
		const snapshot = page(test.rows.map((row, index) => ({
			cursor: { epoch: "timeline-1", sequence: index + 1 },
			item: { ...row, itemId: `item-${index + 1}`, providerMessageId: null, createdAtMs: index + 1 },
		})) as AgentTimelinePageV1["rows"]);
		if (test.cloud) snapshot.place = { kind: "cloud" };
		snapshot.binding.providerId = test.providerId;
		snapshot.binding.providerConversationRef = test.providerConversationRef;
		snapshot.activeTurn = test.activeTurn;
		expect(observedCloudTurnUnconfirmed(snapshot)).toBe(test.unconfirmed);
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

	it("names the person's prompt, not Dure's notice after it", () => {
		const snapshot = page([
			{
				cursor: { epoch: "timeline-1", sequence: 1 },
				item: { itemId: "prompt", turnId: "turn", clientMessageId: "prompt-1",
					providerMessageId: null, createdAtMs: 100,
					body: { type: "message", role: "user", markdown: "Review this" } },
			},
			{
				cursor: { epoch: "timeline-1", sequence: 2 },
				item: { itemId: "notice", turnId: "turn", clientMessageId: "child-results-1",
					providerMessageId: null, createdAtMs: 200,
					body: { type: "notice", markdown: "Your child Run **work-5** finished a turn.",
						notice: { kind: "child_results", revision: "3f2a",
							parts: [{ agentId: null, name: "work-5", outcome: "turn_completed" }] } } },
			},
		]);
		expect(observedConversationActivity(snapshot).text).toBe("Review this");
	});

	it("keeps the prompt before a /compact, which its summary stands for", () => {
		const row = (
			sequence: number,
			clientMessageId: string,
			body: AgentTimelinePageV1["rows"][number]["item"]["body"],
		): AgentTimelinePageV1["rows"][number] => ({
			cursor: { epoch: "timeline-1", sequence },
			item: { itemId: `item-${sequence}`, turnId: null, clientMessageId,
				providerMessageId: null, createdAtMs: sequence * 100, body },
		});
		const snapshot = page([
			row(1, "prompt-1", { type: "message", role: "user", markdown: "Open the pull request." }),
			row(2, "prompt-2", { type: "message", role: "user", markdown: "/compact keep it" }),
			row(3, "prompt-2", { type: "conversation_summary", markdown: "Summary",
				trigger: "manual", command: "/compact keep it" }),
		]);
		expect(observedConversationActivity(snapshot)).toEqual({
			text: "Open the pull request.",
			at: 300,
		});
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

describe("observedTurnSettings", () => {
	it("reads what the runtime said it runs last", () => {
		expect(
			observedTurnSettings(
				page([
					evidence("settings-1", 1, "turn_settings", {
						phase: "ran",
						model: "gpt-5.5",
						effort: "low",
					}),
					evidence("settings-2", 2, "turn_settings", {
						phase: "ran",
						model: "gpt-5.4",
						effort: null,
					}),
				]),
			),
		).toEqual({ model: "gpt-5.4", effort: null });
	});

	it("reads the newest turn that started with values the runtime hadn't said it runs, and whether its end came", () => {
		const ran = (sequence: number, effort: string) =>
			evidence(`ran-${sequence}`, sequence, "turn_settings", {
				phase: "ran",
				model: "gpt-5.4",
				effort,
			});
		const started = evidence("started-2", 2, "turn_settings", {
			phase: "started",
			model: "gpt-5.4",
			effort: "high",
		});

		// The turn runs: nothing has said what it ran.
		expect(observedTurnSettings(page([ran(1, "low"), started]))).toEqual({
			model: "gpt-5.4",
			effort: "low",
			started: { model: "gpt-5.4", effort: "high", ended: false },
		});
		// Its end said what it ran.
		expect(
			observedTurnSettings(page([ran(1, "low"), started, ran(3, "low")])),
		).toEqual({
			model: "gpt-5.4",
			effort: "low",
			started: { model: "gpt-5.4", effort: "high", ended: true },
		});
		// A page whose window starts at the turn: what runs is unknown.
		expect(observedTurnSettings(page([started]))).toEqual({
			model: null,
			effort: null,
			started: { model: "gpt-5.4", effort: "high", ended: false },
		});
		// A phase this reader doesn't know says nothing.
		expect(
			observedTurnSettings(
				page([evidence("later", 1, "turn_settings", { phase: "asked", model: "gpt-5.4" })]),
			),
		).toBeUndefined();
	});

	it("is null for a session that reports none, and never reads other evidence", () => {
		const ready: AgentTimelinePageV1["rows"][number] = {
			cursor: { epoch: "timeline-1", sequence: 1 },
			item: {
				itemId: "ready",
				turnId: null,
				clientMessageId: null,
				providerMessageId: null,
				createdAtMs: 1,
				body: { type: "lifecycle", state: "session_ready", detail: null },
			},
		};
		expect(
			observedTurnSettings(
				page([
					ready,
					evidence("init", 2, "provider_session_initialized", {
						model: "gpt-5.5",
					}),
				]),
			),
		).toBeNull();
		expect(
			observedTurnSettings(
				page([
					evidence("bad", 1, "turn_settings", { phase: "ran", model: 5, effort: "" }),
				]),
			),
		).toEqual({ model: null, effort: null });
	});

	it("reads only the session the page shows last", () => {
		const session = (
			itemId: string,
			sequence: number,
			state: "session_ready" | "session_exited",
		): AgentTimelinePageV1["rows"][number] => ({
			cursor: { epoch: "timeline-1", sequence },
			item: {
				itemId,
				turnId: null,
				clientMessageId: null,
				providerMessageId: null,
				createdAtMs: sequence,
				body: { type: "lifecycle", state, detail: null },
			},
		});
		const reported = evidence("settings-1", 2, "turn_settings", {
			phase: "ran",
			model: "gpt-5.4",
			effort: "high",
		});

		// A runtime that ended, or one that began since, has not said it.
		expect(
			observedTurnSettings(
				page([session("ready-1", 1, "session_ready"), reported, session("exit", 3, "session_exited")]),
			),
		).toBeNull();
		expect(
			observedTurnSettings(
				page([session("ready-1", 1, "session_ready"), reported, session("ready-2", 3, "session_ready")]),
			),
		).toBeNull();
		// The session's own report, after it began, counts.
		expect(
			observedTurnSettings(page([session("ready-1", 1, "session_ready"), reported])),
		).toEqual({ model: "gpt-5.4", effort: "high" });
		// A page that holds neither, as a long turn leaves it, knows nothing.
		expect(observedTurnSettings(page([]))).toBeUndefined();
		expect(observedTurnSettings(undefined)).toBeUndefined();
	});

	it("reads session_turn_settings as inSession and drops started picks after failed, canceled, silent or later turns (#2718)", () => {
		const ran = evidence("ran-1", 1, "session_turn_settings", {
			phase: "ran",
			model: "claude-sonnet-5-6",
			effort: "low",
		});
		const started = evidence("started-2", 2, "session_turn_settings", {
			phase: "started",
			model: "opus",
			effort: "high",
		});
		const lifecycle = (
			sequence: number,
			state:
				| "session_ready"
				| "turn_failed"
				| "turn_canceled"
				| "turn_completed",
		): AgentTimelinePageV1["rows"][number] => ({
			cursor: { epoch: "timeline-1", sequence },
			item: {
				itemId: `${state}-${sequence}`,
				turnId: null,
				clientMessageId: null,
				providerMessageId: null,
				createdAtMs: sequence,
				body: { type: "lifecycle", state, detail: null },
			},
		});

		expect(observedTurnSettings(page([ran, started]))).toEqual({
			model: "claude-sonnet-5-6",
			effort: "low",
			inSession: true,
			started: { model: "opus", effort: "high", ended: false },
		});
		for (const state of ["turn_failed", "turn_canceled", "turn_completed"] as const) {
			expect(
				observedTurnSettings(page([ran, started, lifecycle(3, state)])),
			).toEqual({
				model: "claude-sonnet-5-6",
				effort: "low",
				inSession: true,
			});
		}
		// When `ran` follows `turn_completed`, `started.ended` stays true so
		// unconfirmed picks can be reported as not taken.
		const ran4 = evidence("ran-4", 4, "session_turn_settings", {
			phase: "ran",
			model: "claude-sonnet-5-6",
			effort: "low",
		});
		expect(
			observedTurnSettings(
				page([ran, started, lifecycle(3, "turn_completed"), ran4]),
			),
		).toEqual({
			model: "claude-sonnet-5-6",
			effort: "low",
			inSession: true,
			started: { model: "opus", effort: "high", ended: true },
		});
		// A later unchanged turn's `ran` does not revive an earlier turn's `started`.
		expect(
			observedTurnSettings(
				page([
					ran,
					started,
					lifecycle(3, "turn_completed"),
					ran4,
					lifecycle(5, "turn_completed"),
					evidence("ran-6", 6, "session_turn_settings", {
						phase: "ran",
						model: "claude-sonnet-5-6",
						effort: "low",
					}),
				]),
			),
		).toEqual({
			model: "claude-sonnet-5-6",
			effort: "low",
			inSession: true,
		});
		// Bounded page with `session_ready + started + turn_failed` keeps
		// in-session turn settings enabled instead of collapsing to null.
		expect(
			observedTurnSettings(
				page([lifecycle(1, "session_ready"), started, lifecycle(3, "turn_failed")]),
			),
		).toEqual({
			model: null,
			effort: null,
			inSession: true,
		});

		// Long turn pushes `ran` off the page, leaving `started`: reducer keeps
		// previous model/effort, and clears `started` when the turn aborts —
		// even if `started` also scrolled off the page.
		const initial = reduceObservedTurnSettings(undefined, page([ran]));
		const longRunning = reduceObservedTurnSettings(initial, page([started]));
		expect(longRunning.observed).toEqual({
			model: "claude-sonnet-5-6",
			effort: "low",
			inSession: true,
			started: { model: "opus", effort: "high", ended: false },
		});
		expect(
			reduceObservedTurnSettings(
				longRunning,
				page([started, lifecycle(3, "turn_failed")]),
			).observed,
		).toEqual({
			model: "claude-sonnet-5-6",
			effort: "low",
			inSession: true,
		});
		expect(
			reduceObservedTurnSettings(longRunning, page([lifecycle(3, "turn_canceled")]))
				.observed,
		).toEqual({
			model: "claude-sonnet-5-6",
			effort: "low",
			inSession: true,
		});
		// An earlier aborted turn on the page before a new active turn's `started`
		// must NOT clear the active turn's `started`.
		expect(
			reduceObservedTurnSettings(
				initial,
				page([lifecycle(2, "turn_failed"), started]),
			).observed,
		).toEqual({
			model: "claude-sonnet-5-6",
			effort: "low",
			inSession: true,
			started: { model: "opus", effort: "high", ended: false },
		});
		// Long turn pushes `started` itself off the 128-row page, then ends with
		// `turn_completed` + `ran` (e.g. capped effort): preserve the active
		// turn's `started` as `ended: true` across that `ran` row and any later
		// non-turn refreshes of the same page, then drop it on the next turn's `ran`.
		const scrolledOut = reduceObservedTurnSettings(longRunning, page([]));
		expect(scrolledOut).toEqual(longRunning);
		const ran151 = evidence("ran-151", 151, "session_turn_settings", {
			phase: "ran",
			model: "claude-sonnet-5-6",
			effort: "low",
		});
		const cappedEnd = reduceObservedTurnSettings(
			scrolledOut,
			page([lifecycle(150, "turn_completed"), ran151]),
		);
		expect(cappedEnd.observed).toEqual({
			model: "claude-sonnet-5-6",
			effort: "low",
			inSession: true,
			started: { model: "opus", effort: "high", ended: true },
		});
		const refreshedSameTurn = reduceObservedTurnSettings(
			cappedEnd,
			page([
				lifecycle(150, "turn_completed"),
				ran151,
				evidence("usage-152", 152, "context_usage", { tokens: 100 }),
			]),
		);
		expect(refreshedSameTurn.observed).toEqual(cappedEnd.observed);
		expect(
			reduceObservedTurnSettings(
				refreshedSameTurn,
				page([
					lifecycle(160, "turn_completed"),
					evidence("ran-161", 161, "session_turn_settings", {
						phase: "ran",
						model: "claude-sonnet-5-6",
						effort: "low",
					}),
				]),
			).observed,
		).toEqual({
			model: "claude-sonnet-5-6",
			effort: "low",
			inSession: true,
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

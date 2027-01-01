import { beforeEach, describe, expect, it, vi } from "vitest";
import { AgentChatSessionController } from "@/lib/agents/chat/agentChatSessionController";
import { chatCardMessage } from "@/lib/agents/chat/chatCardMessage";
import { createAgentChatSessionRegistry } from "@/lib/agents/chat/agentChatSessionRegistry";
import { observedProviderExit } from "@/lib/agents/chat/observedRuntimeFacts";
import type {
	AgentQueuedTurnRecordV1,
	AgentTimelineReadRequestV1,
	AgentTimelineReadV1,
	AgentTimelineRowV1,
} from "@/lib/agents/chat/agentConversationContract";
import type { AgentNoticeV1 } from "@/lib/agents/chat/agentConversationTypes";
import { resendIds } from "@/lib/agents/chat/unconfirmedResend";
import { unconfirmedToSendAgain } from "@/lib/agents/chat/failedTurnResend";
import type {
	AgentConversationInvalidationV1,
	DureAgentConversationClient,
} from "@/lib/ipc/dureAgentConversation";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { t } from "@/lib/i18n";
import { backendWithoutDeliverInput } from "@/test/agentConversationClientFixture";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import {
	type AgentChatSubmission,
	agentChatSubmissionKey,
} from "./agentChatSubmission";
import { START_NOTE_MS } from "./agentChatSubmissionController";
import { agentChatSubmissionStore } from "./agentChatSubmissionStore";

const storedSubmissions = vi.hoisted(
	() => new Map<string, AgentChatSubmission>(),
);
/** How many of the store's next removals fail. */
const failingRemovals = vi.hoisted(() => ({ left: 0 }));
vi.mock("./agentChatSubmissionStore", () => ({
	agentChatSubmissionStore: {
		subscribe: () => () => {},
		list: async (agentId: string, session: string) =>
			[...storedSubmissions.values()].filter(
				(x) =>
					x.agentId === agentId && x.request.interactionSessionId === session,
			),
		put: async (x: AgentChatSubmission) => {
			storedSubmissions.set(agentChatSubmissionKey(x), x);
		},
		remove: async (x: AgentChatSubmission) => {
			if (failingRemovals.left > 0) {
				failingRemovals.left -= 1;
				throw new Error("store unavailable");
			}
			storedSubmissions.delete(agentChatSubmissionKey(x));
		},
	},
}));
beforeEach(() => {
	storedSubmissions.clear();
	failingRemovals.left = 0;
});

const ROUTE_AUTHORITY = testDureBackendRouteAuthority("backend", "one");

function read(providerId = "claude"): AgentTimelineReadV1 {
	return {
		type: "page",
		page: {
			binding: {
				schemaVersion: 1,
				interactionSessionId: "interaction-1",
				agentId: "agent-1",
				providerId,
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
			finalCursor: { epoch: "timeline-1", sequence: 0 },
			hasMore: false,
		},
	};
}

function client(
	initial: AgentTimelineReadV1 = read(),
	authority = () => ROUTE_AUTHORITY,
) {
	if (initial.type !== "page") throw new Error("expected page fixture");
	let invalidation:
		| ((event: AgentConversationInvalidationV1) => void)
		| undefined;
	const close = vi.fn(async () => {});
	const queued = new Map<string, AgentQueuedTurnRecordV1>();
	/** Dure's notices among the queued inputs, as a v8 backend marks them. */
	const notices = new Map<string, AgentNoticeV1>();
	let sequence = initial.page.finalCursor.sequence;
	const queuePage = (afterSequence = 0) => {
		const inputs = [...queued.values()]
			.filter(
				(receipt) =>
					receipt.state === "queued" &&
					receipt.timelineCursor.sequence > afterSequence,
			)
			.map((receipt) => {
				const notice = notices.get(receipt.intent.clientMessageId);
				return {
					clientMessageId: receipt.intent.clientMessageId,
					sequence: receipt.timelineCursor.sequence,
					preview: receipt.intent.input.slice(0, 512),
					...(notice ? { notice } : {}),
				};
			});
		return {
			interactionSessionId: initial.page.binding.interactionSessionId,
			inputs: inputs.slice(0, 64),
			nextAfter: inputs.length > 64 ? inputs[63].sequence : null,
		};
	};
	const queueRows: AgentTimelineRowV1[] = [];
	const appendQueueEvent = (receipt: AgentQueuedTurnRecordV1) =>
		queueRows.push({
			cursor: { epoch: initial.page.binding.timelineEpoch, sequence },
			item: {
				itemId: `queue-${sequence}`,
				turnId: receipt.intent.turnId,
				clientMessageId: receipt.intent.clientMessageId,
				providerMessageId: null,
				body: { type: "queued_input", state: receipt.state },
				createdAtMs: receipt.intent.requestedAtMs,
			},
		});
	const observed = (
		source: AgentTimelineReadV1 = initial,
		request?: AgentTimelineReadRequestV1,
	): AgentTimelineReadV1 => {
		if (source.type !== "page" || queued.size === 0) return source;
		const all = [...source.page.rows, ...queueRows].sort(
			(a, b) => a.cursor.sequence - b.cursor.sequence,
		);
		const rows =
			request?.direction === "after"
				? all.filter(
						(row) => row.cursor.sequence > (request.cursor?.sequence ?? 0),
					)
				: all;
		const through =
			request?.direction === "after"
				? (rows[rows.length - 1]?.cursor.sequence ??
					request.cursor?.sequence ??
					0)
				: Math.max(sequence, source.page.finalCursor.sequence);
		return {
			...source,
			page: {
				...source.page,
				rows,
				queuedInputs: queuePage(),
				finalCursor: { ...source.page.finalCursor, sequence: through },
			},
		};
	};
	const transport: DureAgentConversationClient = {
		inspectInput: vi.fn(async (request) => {
			const input = queued.get(request.clientMessageId);
			return input
				? { kind: "queued" as const, intent: input.intent, state: input.state }
				: null;
		}),
		readQueue: vi.fn(async (request) => queuePage(request.afterSequence)),
		readProviderHistory: vi.fn(async () => null),
		enqueueTurn: vi.fn(async (intent) => {
			const prior = queued.get(intent.clientMessageId);
			if (prior) return prior;
			const receipt: AgentQueuedTurnRecordV1 = {
				intent,
				state: "queued",
				timelineCursor: {
					epoch: initial.page.binding.timelineEpoch,
					sequence: ++sequence,
				},
			};
			queued.set(intent.clientMessageId, receipt);
			appendQueueEvent(receipt);
			return receipt;
		}),
		cancelQueuedTurn: vi.fn(async (request) => {
			const receipt = queued.get(request.clientMessageId);
			if (!receipt || receipt.state === "dispatched")
				throw new Error("queue input already dispatched");
			const canceled: AgentQueuedTurnRecordV1 = {
				...receipt,
				state: "canceled",
			};
			queued.set(request.clientMessageId, canceled);
			sequence += 1;
			appendQueueEvent(canceled);
			return canceled;
		}),
		putGoal: async () => {
			throw new Error("unused fixture goal write");
		},
		inspect: vi.fn(async () => ({
			backend: authority().backend,
			routeAuthority: authority(),
			binding: initial.page.binding,
		})),
		recover: vi.fn(async (binding) => binding),
		read: vi.fn(async (request) => ({
			backend: authority().backend,
			routeAuthority: authority(),
			read: observed(initial, request),
		})),
		subscribe: vi.fn(async (_request, onInvalidation) => {
			invalidation = onInvalidation;
			return {
				subscriptionId: "subscription-1",
				backend: authority().backend,
				routeAuthority: authority(),
				initial: observed(),
				close,
			};
		}),
		continueTurn: async () => {
			throw new Error("Unexpected automatic continuation in this fixture");
		},
		startTurn: vi.fn(async () => "accepted" as const),
		deliverInput: vi.fn<DureAgentConversationClient["deliverInput"]>(
			async () => {
				throw backendWithoutDeliverInput();
			},
		),
		steerTurn: vi.fn(async () => {}),
		answerPending: vi.fn(async () => {}),
		interruptTurn: vi.fn(async () => {}),
	};
	return {
		close,
		invalidation: () => invalidation,
		transport,
		queuePage,
		queued,
		notices,
		project: observed,
	};
}

async function settle() {
	await Promise.resolve();
	await Promise.resolve();
	await Promise.resolve();
}

function runtimeUnavailable() {
	return new DureBackendRequestError(
		"agent_conversation_runtime_unavailable",
		"runtime unavailable",
		{ kind: "operation", disposition: "retry_same" },
	);
}

function terminalProviderFailure() {
	return new DureBackendRequestError(
		"agent_conversation_provider_failed",
		"provider failed",
		{ kind: "operation", disposition: "terminal" },
	);
}

function authorityChanged() {
	return new DureBackendRequestError(
		"backend_transport_authority_changed",
		"backend route changed",
		{ kind: "authority_changed" },
	);
}

function recoveryConflict() {
	return new DureBackendRequestError(
		"agent_conversation_conflict",
		"conversation binding changed",
		{ kind: "operation", disposition: "retry_same" },
	);
}

function staleGeneration() {
	return new DureBackendRequestError(
		"agent_conversation_conflict",
		"conversation generation changed",
		{ kind: "operation", disposition: "stale_generation" },
	);
}

function messageRow(sequence: number) {
	return {
		cursor: { epoch: "timeline-1", sequence },
		item: {
			itemId: `item-${sequence}`,
			turnId: null,
			clientMessageId: null,
			providerMessageId: `provider-message-${sequence}`,
			body: {
				type: "message" as const,
				role: "assistant" as const,
				markdown: `${sequence}`,
			},
			createdAtMs: sequence,
		},
	};
}

function lifecycleRow(
	sequence: number,
	state: "session_ready" | "session_exited",
	detail: string | null,
): AgentTimelineRowV1 {
	return {
		cursor: { epoch: "timeline-1", sequence },
		item: {
			itemId: `lifecycle-${sequence}`,
			turnId: null,
			clientMessageId: null,
			providerMessageId: null,
			body: { type: "lifecycle", state, detail },
			createdAtMs: sequence,
		},
	};
}

function delta(sequence: number, hasMore = false): AgentTimelineReadV1 {
	return deltaRange(sequence, sequence, hasMore);
}

function deltaRange(
	firstSequence: number,
	lastSequence: number,
	hasMore = false,
): AgentTimelineReadV1 {
	const value = read();
	if (value.type !== "page") throw new Error("expected page fixture");
	value.page.finalCursor.sequence = lastSequence;
	value.page.hasMore = hasMore;
	value.page.rows = Array.from(
		{ length: lastSequence - firstSequence + 1 },
		(_, index) => messageRow(firstSequence + index),
	);
	return value;
}

describe("AgentChatSessionController", () => {
	it("clears the slow wait when recovery starts and exposes a terminal failure and Retry", async () => {
		vi.useFakeTimers();
		const fixture = client(delta(1));
		const subscribe = vi.mocked(fixture.transport.subscribe);
		subscribe.mockRejectedValueOnce(new DureBackendRequestError("backend_request_deadline_exceeded", "late", {
			kind: "operation", disposition: "retry_same",
		})).mockImplementationOnce(async () => {
			await new Promise((resolve) => setTimeout(resolve, 11_000));
			throw runtimeUnavailable();
		});
		let refuse!: (error: unknown) => void;
		vi.mocked(fixture.transport.recover).mockImplementationOnce(() => new Promise((_, reject) => { refuse = reject; }));
		const controller = new AgentChatSessionController({
			agentId: "agent-1", interactionSessionId: "interaction-1", client: fixture.transport,
		});
		try {
			controller.start();
			await vi.advanceTimersByTimeAsync(10_000);
			expect(controller.getSnapshot().backendWait).toBe("busy");
			await vi.advanceTimersByTimeAsync(1_250);
			expect(fixture.transport.recover).toHaveBeenCalledOnce();
			expect.soft(controller.getSnapshot().backendWait).toBeUndefined();
			refuse(terminalProviderFailure());
			await vi.advanceTimersByTimeAsync(15_000);
			expect(controller.getSnapshot()).toMatchObject({ phase: "error", error: "provider failed" });
			expect.soft(controller.getSnapshot().backendWait).toBeUndefined();
			expect(chatCardMessage(controller.getSettledSnapshot())?.action?.run).toBe("retryConnection");
			controller.retryConnection();
			await vi.advanceTimersByTimeAsync(0);
			expect(controller.getSnapshot().phase).toBe("ready");
		} finally {
			controller.stop();
			vi.useRealTimers();
		}
	});

	it("finishes a runtime handoff while hidden even when the first inspection misses", async () => {
		vi.useFakeTimers();
		const fixture = client(delta(1));
		const controller = new AgentChatSessionController({
			agentId: "agent-1", interactionSessionId: "interaction-1", client: fixture.transport,
		});
		try {
			controller.start();
			await vi.advanceTimersByTimeAsync(0);
			vi.stubGlobal("document", Object.assign(new EventTarget(), { visibilityState: "hidden" }));
			vi.mocked(fixture.transport.inspect).mockRejectedValueOnce(new Error("switching"));
			fixture.invalidation()?.({
				kind: "changed", interactionSessionId: "interaction-1",
				timelineCursor: { epoch: "timeline-1", sequence: 2 }, kinds: ["runtime"],
			});
			await vi.advanceTimersByTimeAsync(250);
			expect(fixture.transport.subscribe).toHaveBeenCalledTimes(2);
			expect(controller.getSnapshot().reconnecting).toBe(false);
		} finally {
			controller.stop();
			vi.unstubAllGlobals();
			vi.useRealTimers();
		}
	});

	it.each(["visible", "hidden"])("does not infer a busy backend from an inspection deadline while %s", async (visibilityState) => {
		vi.useFakeTimers();
		const page = Object.assign(new EventTarget(), { visibilityState });
		vi.stubGlobal("document", page);
		const fixture = client(delta(1));
		vi.mocked(fixture.transport.inspect).mockRejectedValueOnce(
			new DureBackendRequestError("backend_request_deadline_exceeded", "late", {
				kind: "operation", disposition: "retry_same",
			}),
		);
		const status = vi.fn().mockResolvedValue({ says: "unreachable" });
		const controller = new AgentChatSessionController({
			agentId: "agent-1", interactionSessionId: "interaction-1", client: fixture.transport,
			backend: { profile: "build", status, serverName: () => "Build room" },
		});
		try {
			controller.start();
			await vi.advanceTimersByTimeAsync(0);
			if (visibilityState === "hidden") {
				await vi.advanceTimersByTimeAsync(12_000);
				expect(status).not.toHaveBeenCalled();
				expect(controller.getSnapshot().backendWait).toBe("waiting");
				page.visibilityState = "visible";
				page.dispatchEvent(new Event("visibilitychange"));
			} else {
				expect(controller.getSnapshot().backendWait).toBe("unreachable");
				expect(status).toHaveBeenCalledOnce();
			}
			await vi.advanceTimersByTimeAsync(250);
			expect(controller.getSnapshot().backendWait).toBeUndefined();
			expect(controller.getSnapshot().phase).toBe("ready");
		} finally {
			controller.stop();
			vi.unstubAllGlobals();
			vi.useRealTimers();
		}
	});

	it("checks the server before calling a late inspection unreachable", async () => {
		vi.useFakeTimers();
		const fixture = client(delta(1));
		const late = new DureBackendRequestError("backend_transport_timeout", "late", { kind: "transport" });
		vi.mocked(fixture.transport.inspect).mockRejectedValueOnce(late).mockRejectedValueOnce(late);
		const status = vi.fn().mockResolvedValueOnce({ says: "old" }).mockResolvedValueOnce({ says: "unreachable" });
		const controller = new AgentChatSessionController({
			agentId: "agent-1", interactionSessionId: "interaction-1", client: fixture.transport,
			backend: { profile: "build", status, serverName: () => "Build room" },
		});
		try {
			controller.start();
			await vi.advanceTimersByTimeAsync(0);
			expect(controller.getSnapshot()).toMatchObject({ backendWait: "waiting", backendServer: "Build room" });
			await vi.advanceTimersByTimeAsync(250);
			expect(controller.getSnapshot().backendWait).toBe("unreachable");
			await vi.advanceTimersByTimeAsync(500);
			expect(controller.getSnapshot().backendWait).toBeUndefined();
			expect(status).toHaveBeenCalledTimes(2);
		} finally {
			controller.stop();
			vi.useRealTimers();
		}
	});

	it("waits for evidence of a live server after a subscription breaks", async () => {
		vi.useFakeTimers();
		const fixture = client(delta(1));
		const timeout = new DureBackendRequestError("backend_transport_timeout", "late", { kind: "transport" });
		const status = vi.fn(async () => {
			await new Promise((resolve) => setTimeout(resolve, 10_000));
			return { says: "unreachable" } as const;
		});
		const controller = new AgentChatSessionController({
			agentId: "agent-1", interactionSessionId: "interaction-1", client: fixture.transport,
			backend: { profile: "build", status, serverName: () => "Build room" },
		});
		try {
			controller.start();
			await vi.advanceTimersByTimeAsync(0);
			vi.mocked(fixture.transport.inspect).mockImplementationOnce(async () => {
				await new Promise((resolve) => setTimeout(resolve, 11_000));
				throw timeout;
			});
			fixture.invalidation()?.({ kind: "error", error: timeout });
			await vi.advanceTimersByTimeAsync(10_250);
			expect(status).not.toHaveBeenCalled();
			expect.soft(controller.getSnapshot().backendWait).toBe("waiting");
			await vi.advanceTimersByTimeAsync(10_999);
			expect(status).toHaveBeenCalledOnce();
			expect.soft(controller.getSnapshot().backendWait).toBe("waiting");
			await vi.advanceTimersByTimeAsync(1);
			expect(controller.getSnapshot().backendWait).toBe("unreachable");
			await vi.advanceTimersByTimeAsync(500);
			expect(controller.getSnapshot().backendWait).toBeUndefined();
		} finally {
			controller.stop();
			vi.useRealTimers();
		}
	});

	it("starts the quiet interval at the first successful inspection after a disconnect", async () => {
		vi.useFakeTimers();
		const fixture = client(delta(1));
		const controller = new AgentChatSessionController({
			agentId: "agent-1", interactionSessionId: "interaction-1", client: fixture.transport,
		});
		try {
			controller.start();
			await vi.advanceTimersByTimeAsync(0);
			vi.mocked(fixture.transport.subscribe).mockReturnValueOnce(new Promise(() => {}));
			fixture.invalidation()?.({
				kind: "error",
				error: new DureBackendRequestError("backend_transport_timeout", "late", { kind: "transport" }),
			});
			// The first reconnect inspects at 250 ms, then waits on subscribe.
			await vi.advanceTimersByTimeAsync(10_249);
			expect(fixture.transport.inspect).toHaveBeenCalledTimes(2);
			expect(controller.getSnapshot().backendWait).toBe("waiting");
			await vi.advanceTimersByTimeAsync(1);
			expect(controller.getSnapshot().backendWait).toBe("busy");
		} finally {
			controller.stop();
			vi.useRealTimers();
		}
	});

	it("holds an earlier slow timer until the pending status answers", async () => {
		vi.useFakeTimers();
		const fixture = client(delta(1));
		const timeout = new DureBackendRequestError("backend_transport_timeout", "late", { kind: "transport" });
		vi.mocked(fixture.transport.subscribe).mockRejectedValueOnce(timeout);
		const status = vi.fn(async () => {
			await new Promise((resolve) => setTimeout(resolve, 10_000));
			return { says: "old" } as const;
		});
		const controller = new AgentChatSessionController({
			agentId: "agent-1", interactionSessionId: "interaction-1", client: fixture.transport,
			backend: { profile: "build", status, serverName: () => "Build room" },
		});
		try {
			controller.start();
			await vi.advanceTimersByTimeAsync(0);
			vi.mocked(fixture.transport.inspect).mockRejectedValueOnce(timeout);
			await vi.advanceTimersByTimeAsync(10_249);
			expect(status).toHaveBeenCalledOnce();
			expect(controller.getSnapshot().backendWait).toBe("waiting");
			await vi.advanceTimersByTimeAsync(1);
			expect(controller.getSnapshot().backendWait).toBe("busy");
			await vi.advanceTimersByTimeAsync(500);
			expect(controller.getSnapshot().backendWait).toBeUndefined();
		} finally {
			controller.stop();
			vi.useRealTimers();
		}
	});

	it("defers a failed delta while hidden and catches an event during resubscription", async () => {
		vi.useFakeTimers();
		const fixture = client(delta(1));
		const controller = new AgentChatSessionController({
			agentId: "agent-1", interactionSessionId: "interaction-1", client: fixture.transport,
		});
		const changed = (sequence: number): AgentConversationInvalidationV1 => ({
			kind: "changed", interactionSessionId: "interaction-1",
			timelineCursor: { epoch: "timeline-1", sequence }, kinds: ["timeline"],
		});
		try {
			controller.start();
			await vi.advanceTimersByTimeAsync(0);
			const subscribe = vi.mocked(fixture.transport.subscribe);
			const next = subscribe.getMockImplementation()!;
			subscribe.mockImplementationOnce(async (request, notify) => {
				const opened = await next(request, notify);
				notify(changed(3));
				return { ...opened, initial: deltaRange(1, 2) };
			});
			const read = vi.mocked(fixture.transport.read);
			read.mockRejectedValueOnce(new DureBackendRequestError("backend_transport_timeout", "late", { kind: "transport" }))
				.mockResolvedValueOnce({ backend: ROUTE_AUTHORITY.backend, routeAuthority: ROUTE_AUTHORITY, read: delta(3) });
			fixture.invalidation()?.(changed(2));
			await vi.advanceTimersByTimeAsync(0);
			const page = Object.assign(new EventTarget(), { visibilityState: "hidden" });
			vi.stubGlobal("document", page);
			await vi.advanceTimersByTimeAsync(20_000);
			expect(subscribe).toHaveBeenCalledOnce();
			page.visibilityState = "visible";
			page.dispatchEvent(new Event("visibilitychange"));
			await vi.advanceTimersByTimeAsync(0);
			expect(read.mock.calls[1][0].cursor?.sequence).toBe(2);
			expect(controller.getSnapshot().page?.rows).toEqual([messageRow(1), messageRow(2), messageRow(3)]);
		} finally {
			controller.stop();
			vi.unstubAllGlobals();
			vi.useRealTimers();
		}
	});

	it("waits for a late subscription while inspection answers, then shows the whole tail once", async () => {
		vi.useFakeTimers();
		const fixture = client(deltaRange(1, 3));
		const subscribe = vi.mocked(fixture.transport.subscribe);
		const next = subscribe.getMockImplementation()!;
		subscribe.mockImplementationOnce(async () => {
			await new Promise((resolve) => setTimeout(resolve, 20_001));
			throw new DureBackendRequestError("backend_request_deadline_exceeded", "late", {
				kind: "operation", disposition: "retry_same",
			});
		});
		subscribe.mockImplementationOnce(async (...args) => {
			await new Promise((resolve) => setTimeout(resolve, 12_000));
			return next(...args);
		});
		const controller = new AgentChatSessionController({
			agentId: "agent-1", interactionSessionId: "interaction-1", client: fixture.transport,
		});
		try {
			controller.start();
			await vi.advanceTimersByTimeAsync(20_001);
			expect(controller.getSnapshot().phase).toBe("connecting");
			expect(controller.getSnapshot().error).toBeUndefined();
			await vi.advanceTimersByTimeAsync(9_999);
			expect(fixture.transport.inspect).toHaveBeenCalledTimes(2);
			expect(controller.getSnapshot().backendWait).toBe("waiting");
			await vi.advanceTimersByTimeAsync(1);
			expect(controller.getSnapshot().backendWait).toBe("busy");
			await vi.advanceTimersByTimeAsync(3_000);
			expect(controller.getSnapshot().backendWait).toBeUndefined();
			expect(controller.getSnapshot().page?.rows).toEqual([messageRow(1), messageRow(2), messageRow(3)]);
			expect(subscribe).toHaveBeenCalledTimes(2);
		} finally {
			controller.stop();
			vi.useRealTimers();
		}
	});

	it.each([true, false])(
		"reconciles recovery retirement without dropping an unpersisted input (stored=%s)",
		async (persisted) => {
			const fixture = client();
			let changed = () => {};
			vi.mocked(fixture.transport.startTurn).mockRejectedValue(
				new Error("response lost"),
			);
			const controller = new AgentChatSessionController({
				agentId: "agent-1",
				interactionSessionId: "interaction-1",
				client: fixture.transport,
				submissionStore: {
					subscribe: (listener) => {
						changed = listener;
						return () => {};
					},
					list: async () => [...storedSubmissions.values()],
					put: async (input) => {
						if (!persisted) throw new Error("storage unavailable");
						storedSubmissions.set(agentChatSubmissionKey(input), input);
					},
					remove: async (input) => {
						storedSubmissions.delete(agentChatSubmissionKey(input));
					},
				},
			});
			controller.start();
			try {
				await vi.waitFor(() =>
					expect(controller.getSnapshot().phase).toBe("ready"),
				);
				await expect(controller.send("recoverable input")).rejects.toThrow();
				storedSubmissions.clear(); // Another window finished editing the persisted input.
				changed();
				if (!persisted) {
					// A failed write left the store unchanged. A conversation event
					// still reconciles the in-memory input alongside another notice.
					await settle();
					expect(fixture.transport.read).not.toHaveBeenCalled();
					fixture.invalidation()?.({
						kind: "reset_required",
						interactionSessionId: "interaction-1",
					});
					changed();
				}
				await vi.waitFor(() =>
					expect(fixture.transport.read).toHaveBeenCalled(),
				);
				await settle();
				const restore = vi.fn();
				await controller.editRetryableTurn(restore);
				if (persisted) expect(restore).not.toHaveBeenCalled();
				else expect(restore).toHaveBeenCalledWith(
						"recoverable input",
						expect.stringMatching(/^chat-message-/),
					);
			} finally {
				controller.stop();
			}
		},
	);
	it.each([
		["same backend", "canceled"],
		["same backend", "uncertain"],
		["other backend", "canceled"],
	])(
		"retains a lost edit response after reopening on %s (%s)",
		async (destination, outcome) => {
			let route = ROUTE_AUTHORITY;
			const fixture = client(read(), () => route);
			const create = () =>
				new AgentChatSessionController({
					agentId: "agent-1",
					interactionSessionId: "interaction-1",
					client: fixture.transport,
				});
			const first = create();
			first.start();
			await vi.waitFor(() => expect(first.getSnapshot().phase).toBe("ready"));
			await first.queueMessage("recover the original queue input");
			const id = first.getSnapshot().queuedMessages[0].clientMessageId;
			const cancel = vi
				.mocked(fixture.transport.cancelQueuedTurn)
				.getMockImplementation()!;
			vi.mocked(fixture.transport.cancelQueuedTurn).mockImplementationOnce(
				async (...args) => {
					await cancel(...args);
					throw new Error("edit response lost");
				},
			);
			const restore = vi.fn(() => true);
			await expect(first.dequeueMessage(id, restore)).rejects.toThrow(
				"edit response lost",
			);
			expect(restore).not.toHaveBeenCalled();
			const original = [...storedSubmissions.values()][0];
			expect(original.kind).toBe("edit");
			first.stop();
			if (outcome === "uncertain") {
				vi.mocked(fixture.transport.inspectInput).mockResolvedValue({
					kind: "turn",
					state: "uncertain",
					intent: fixture.queued.get(id)!.intent,
				});
			}
			route = testDureBackendRouteAuthority(
				destination === "same backend" ? "backend" : "other",
				"replacement",
			);
			const reopened = create();
			reopened.start();
			try {
				await vi.waitFor(() =>
					expect(reopened.getSnapshot().phase).toBe("ready"),
				);
				expect(reopened.getSnapshot().pendingQueueEdits).toEqual([
					{ clientMessageId: id, preview: original.request.input },
				]);
				expect(reopened.getSnapshot().queuedMessages).toEqual([]);
				expect(fixture.transport.cancelQueuedTurn).toHaveBeenCalledTimes(1);
				await expect(reopened.retryTurn()).rejects.toThrow("retry_unavailable");
				if (destination === "same backend") {
					await reopened.dequeueMessage(id, restore);
					expect(restore).toHaveBeenCalledWith(original.request.input);
					expect(reopened.getSnapshot().pendingQueueEdits).toEqual([]);
					if (outcome === "uncertain")
						expect(reopened.getSnapshot().actionError).toBe(
							t("ipc.agentConversation.deliveryUnconfirmed"),
						);
					expect(fixture.transport.cancelQueuedTurn).toHaveBeenLastCalledWith(
						{
							schemaVersion: 1,
							interactionSessionId: "interaction-1",
							clientMessageId: id,
						},
						route,
					);
					expect(storedSubmissions.size).toBe(0);
				} else {
					await expect(reopened.dequeueMessage(id, restore)).rejects.toThrow(
						"backend_changed",
					);
					expect(fixture.transport.cancelQueuedTurn).toHaveBeenCalledTimes(1);
					expect([...storedSubmissions.values()]).toEqual([original]);
					expect(restore).not.toHaveBeenCalled();
				}
				expect(fixture.transport.startTurn).not.toHaveBeenCalled();
			} finally {
				first.stop();
				reopened.stop();
			}
		},
	);

	it("keeps a timeline event delivered before subscribe returns the first page", async () => {
		const fixture = client();
		const subscribe = fixture.transport.subscribe;
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: {
				...fixture.transport,
				subscribe: async (request, onInvalidation) => {
					const opened = await subscribe(request, onInvalidation);
					// The client drains events queued before subscribe returned.
					onInvalidation({
						kind: "changed",
						interactionSessionId: "interaction-1",
						timelineCursor: { epoch: "timeline-1", sequence: 1 },
						kinds: ["timeline"],
					});
					return opened;
				},
			},
		});
		vi.mocked(fixture.transport.read).mockResolvedValue({
			backend: ROUTE_AUTHORITY.backend,
			routeAuthority: ROUTE_AUTHORITY,
			read: delta(1),
		});
		controller.start();
		try {
			await vi.waitFor(() =>
				expect(controller.getSnapshot().page?.rows).toEqual([messageRow(1)]),
			);
			expect(fixture.transport.read).toHaveBeenCalledOnce();
			expect(subscribe).toHaveBeenCalledOnce();
		} finally {
			controller.stop();
		}
	});

	it("observes an input committed while the initial store read is still resolving", async () => {
		const fixture = client();
		let changed = () => {};
		let release!: () => void;
		const reading = new Promise<void>((resolve) => {
			release = resolve;
		});
		const list = vi.fn(async () => [...storedSubmissions.values()]);
		list.mockImplementationOnce(async () => {
			await reading;
			return [];
		});
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
			submissionStore: {
				subscribe: (listener) => {
					changed = listener;
					return () => {};
				},
				list,
				put: vi.fn(),
				remove: vi.fn(),
			},
		});
		controller.start();
		try {
			await vi.waitFor(() => expect(list).toHaveBeenCalledOnce());
			const initial = read();
			if (initial.type !== "page") throw new Error("expected page");
			const input: AgentChatSubmission = {
				agentId: "agent-1",
				kind: "edit",
				routeAuthority: ROUTE_AUTHORITY,
				request: {
					schemaVersion: 1,
					interactionSessionId: "interaction-1",
					runtime: initial.page.binding.runtime,
					turnId: "late-turn",
					clientMessageId: "late-input",
					input: "committed during connection",
					requestedAtMs: 1,
				},
			};
			storedSubmissions.set(agentChatSubmissionKey(input), input);
			changed();
			release();
			await vi.waitFor(() =>
				expect(controller.getSnapshot().pendingQueueEdits).toEqual([
					{
						clientMessageId: input.request.clientMessageId,
						preview: input.request.input,
					},
				]),
			);
			expect(fixture.transport.startTurn).not.toHaveBeenCalled();
			expect(fixture.transport.cancelQueuedTurn).not.toHaveBeenCalled();
		} finally {
			release();
			controller.stop();
		}
	});

	it("reobserves edits created and finished by a different view while already connected", async () => {
		const fixture = client();
		let changed = () => {};
		const stop = vi.fn();
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
			submissionStore: {
				subscribe: (listener) => {
					changed = listener;
					return stop;
				},
				list: async () => [...storedSubmissions.values()],
				put: async (input) => {
					storedSubmissions.set(agentChatSubmissionKey(input), input);
				},
				remove: async (input) => {
					storedSubmissions.delete(agentChatSubmissionKey(input));
				},
			},
		});
		controller.start();
		try {
			await vi.waitFor(() =>
				expect(controller.getSnapshot().phase).toBe("ready"),
			);
			const text = "late edit".repeat(120);
			await controller.queueMessage(text);
			const id = controller.getSnapshot().queuedMessages[0].clientMessageId;
			expect(await controller.readQueuedMessage(id)).toBe(text);
			expect(fixture.transport.cancelQueuedTurn).not.toHaveBeenCalled();
			const receipt = await fixture.transport.cancelQueuedTurn(
				{
					schemaVersion: 1,
					interactionSessionId: "interaction-1",
					clientMessageId: id,
				},
				ROUTE_AUTHORITY,
			);
			const input: AgentChatSubmission = {
				agentId: "agent-1",
				kind: "edit",
				request: receipt.intent,
				routeAuthority: ROUTE_AUTHORITY,
			};
			storedSubmissions.set(agentChatSubmissionKey(input), input);
			changed();
			await vi.waitFor(() =>
				expect(controller.getSnapshot().pendingQueueEdits).toHaveLength(1),
			);
			expect(await controller.readQueuedMessage(id)).toBe(text);
			storedSubmissions.delete(agentChatSubmissionKey(input));
			changed();
			await vi.waitFor(() =>
				expect(controller.getSnapshot().pendingQueueEdits).toEqual([]),
			);
			expect(fixture.transport.cancelQueuedTurn).toHaveBeenCalledTimes(1);
			expect(fixture.transport.startTurn).not.toHaveBeenCalled();
		} finally {
			controller.stop();
		}
		expect(stop).toHaveBeenCalledOnce();
	});

	it.each(["ordinary withdrawal", "failed inspection"])(
		"restores text and warns only if delivery is unknown after cancellation (%s)",
		async (outcome) => {
			const fixture = client();
			const controller = await started(fixture);
			try {
				await controller.queueMessage("check the build");
				const id = controller.getSnapshot().queuedMessages[0].clientMessageId;
				if (outcome === "failed inspection") {
					const inspect = vi.mocked(fixture.transport.inspectInput);
					const read = inspect.getMockImplementation()!;
					inspect
						.mockImplementationOnce(read)
						.mockRejectedValueOnce(new Error("offline"));
				}
				const restore = vi.fn(() => true);
				await controller.dequeueMessage(id, restore);
				expect(restore).toHaveBeenCalledWith("check the build");
				expect(controller.getSnapshot().actionError).toBe(
					outcome === "ordinary withdrawal"
						? undefined
						: t("ipc.agentConversation.deliveryUnconfirmed"),
				);
				expect(controller.getSnapshot().pendingQueueEdits).toEqual([]);
			} finally {
				controller.stop();
			}
		},
	);

	it("restores withdrawn text and warns when the cloud may already have it", async () => {
		const fixture = client();
		const controller = await started(fixture);
		try {
			await controller.queueMessage("check the build");
			const id = controller.getSnapshot().queuedMessages[0].clientMessageId;
			const inspect = fixture.transport.inspectInput;
			const read = vi.mocked(inspect).getMockImplementation()!;
			vi.mocked(inspect).mockImplementation(async (request, route) => {
				const input = await read(request, route);
				return input?.state === "canceled"
					? { kind: "turn", state: "uncertain", intent: { ...input.intent, turnId: "cloud-attempt" } }
					: input;
			});
			const restore = vi.fn(() => true);
			await controller.dequeueMessage(id, restore);
			expect(restore).toHaveBeenCalledWith("check the build");
			expect(controller.getSnapshot()).toMatchObject({
				actionError: t("ipc.agentConversation.deliveryUnconfirmed"),
				queuedMessages: [],
				pendingQueueEdits: [],
			});
			expect(fixture.transport.startTurn).not.toHaveBeenCalled();
		} finally {
			controller.stop();
		}
	});

	it("withdraws Dure's queued notice only as the revision the person saw", async () => {
		const fixture = client();
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		try {
			await vi.waitFor(() =>
				expect(controller.getSnapshot().phase).toBe("ready"),
			);
			await controller.queueMessage(
				"Your child Run **work-5** finished a turn.",
			);
			const id = controller.getSnapshot().queuedMessages[0].clientMessageId;
			fixture.notices.set(id, {
				kind: "child_results",
				parts: [{ agentId: null, name: "work-5", outcome: "turn_completed" }],
				revision: "3f2a",
			});
			fixture.invalidation()?.({
				kind: "changed",
				interactionSessionId: "interaction-1",
				timelineCursor: { epoch: "timeline-1", sequence: 1 },
				kinds: ["timeline"],
			});
			await vi.waitFor(() =>
				expect(
					controller.getSnapshot().queuedMessages[0].notice?.revision,
				).toBe("3f2a"),
			);
			await controller.dequeueMessage(id);
			expect(fixture.transport.cancelQueuedTurn).toHaveBeenCalledWith(
				{
					schemaVersion: 1,
					interactionSessionId: "interaction-1",
					clientMessageId: id,
					noticeRevision: "3f2a",
				},
				ROUTE_AUTHORITY,
			);
		} finally {
			controller.stop();
		}
	});

	it("discards an unfinished edit only when explicitly removed", async () => {
		const fixture = client();
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		try {
			await vi.waitFor(() =>
				expect(controller.getSnapshot().phase).toBe("ready"),
			);
			await controller.queueMessage("cancel the unfinished edit");
			const id = controller.getSnapshot().queuedMessages[0].clientMessageId;
			const retiredComposer = vi.fn(() => false);
			await controller.dequeueMessage(id, retiredComposer);
			expect(controller.getSnapshot().pendingQueueEdits).toHaveLength(1);
			await controller.dequeueMessage(id);
			expect(controller.getSnapshot().pendingQueueEdits).toEqual([]);
			expect(storedSubmissions.size).toBe(0);
			expect(retiredComposer).toHaveBeenCalledOnce();
			expect(fixture.transport.startTurn).not.toHaveBeenCalled();
		} finally {
			controller.stop();
		}
	});

	it("does not restore an edit that loses the dispatch race", async () => {
		const fixture = client();
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		try {
			await vi.waitFor(() =>
				expect(controller.getSnapshot().phase).toBe("ready"),
			);
			await controller.queueMessage("already executing");
			const id = controller.getSnapshot().queuedMessages[0].clientMessageId;
			const cancel = vi
				.mocked(fixture.transport.cancelQueuedTurn)
				.getMockImplementation()!;
			vi.mocked(fixture.transport.cancelQueuedTurn).mockImplementationOnce(
				async (...args) => {
					fixture.queued.set(id, {
						...fixture.queued.get(id)!,
						state: "dispatched",
					});
					return cancel(...args);
				},
			);
			const restore = vi.fn(() => true);
			await expect(controller.dequeueMessage(id, restore)).rejects.toThrow(
				"already dispatched",
			);
			expect(restore).not.toHaveBeenCalled();
			expect(controller.getSnapshot().pendingQueueEdits).toEqual([]);
			expect(storedSubmissions.size).toBe(0);
		} finally {
			controller.stop();
		}
	});
	it.each(["start", "enqueue"] as const)(
		"reconciles a lost %s acknowledgment after reopen without sending again",
		async (kind) => {
			const fixture = client();
			const mutation =
				kind === "start"
					? fixture.transport.startTurn
					: fixture.transport.enqueueTurn;
			vi.mocked(mutation).mockRejectedValue(new Error("response lost"));
			const create = () =>
				new AgentChatSessionController({
					agentId: "agent-1",
					interactionSessionId: "interaction-1",
					client: fixture.transport,
				});
			const first = create();
			first.start();
			await vi.waitFor(() => expect(first.getSnapshot().phase).toBe("ready"));
			await expect(
				kind === "start" ? first.send("once") : first.queueMessage("once"),
			).rejects.toThrow("response lost");
			const input = [...storedSubmissions.values()][0];
			first.stop();
			vi.mocked(fixture.transport.inspectInput).mockResolvedValue(
				kind === "start"
					? { kind: "turn", intent: input.request, state: "accepted" }
					: { kind: "queued", intent: input.request, state: "dispatched" },
			);
			const reopened = create();
			reopened.start();
			await vi.waitFor(() =>
				expect(reopened.getSnapshot().phase).toBe("ready"),
			);
			expect(reopened.getSnapshot().retryTurnAvailable).toBe(false);
			expect(storedSubmissions.size).toBe(0);
			expect(mutation).toHaveBeenCalledTimes(1);
			reopened.stop();
		},
	);

	it.each(["prepared", "uncertain", "failed"] as const)(
		"preserves the original request after observing %s without replaying",
		async (state) => {
			const fixture = client();
			vi.mocked(fixture.transport.startTurn).mockRejectedValue(
				new Error("response lost"),
			);
			const create = () =>
				new AgentChatSessionController({
					agentId: "agent-1",
					interactionSessionId: "interaction-1",
					client: fixture.transport,
				});
			const first = create();
			first.start();
			await vi.waitFor(() => expect(first.getSnapshot().phase).toBe("ready"));
			await expect(first.send("retain exact identity")).rejects.toThrow();
			const original = [...storedSubmissions.values()][0];
			first.stop();
			vi.mocked(fixture.transport.inspectInput).mockResolvedValue({
				kind: "turn",
				intent: original.request,
				state,
			});
			const reopened = create();
			reopened.start();
			await vi.waitFor(() =>
				expect(reopened.getSnapshot().phase).toBe("ready"),
			);
			expect(reopened.getSnapshot().retryTurnAvailable).toBe(true);
			expect(reopened.getSnapshot().actionError).toBeTruthy();
			expect([...storedSubmissions.values()]).toEqual([original]);
			expect(fixture.transport.startTurn).toHaveBeenCalledTimes(1);
			reopened.stop();
		},
	);

	it("does not execute before its durable client intent is stored", async () => {
		const fixture = client();
		let release = () => {};
		const persisted = new Promise<void>((resolve) => {
			release = resolve;
		});
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
			submissionStore: {
				subscribe: () => () => {},
				list: async () => [],
				put: () => persisted,
				remove: async () => {},
			},
		});
		controller.start();
		await vi.waitFor(() =>
			expect(controller.getSnapshot().phase).toBe("ready"),
		);
		const sent = controller.send("persist before delivery");
		await settle();
		expect(fixture.transport.startTurn).not.toHaveBeenCalled();
		release();
		await sent;
		expect(fixture.transport.startTurn).toHaveBeenCalledOnce();
		controller.stop();
	});

	it.each(["new-generation", "different-backend", "different-input"] as const)(
		"reconciles %s only through its original backend and intent",
		async (scenario) => {
			const firstClient = client();
			vi.mocked(firstClient.transport.startTurn).mockRejectedValue(
				new Error("response lost"),
			);
			const first = new AgentChatSessionController({
				agentId: "agent-1",
				interactionSessionId: "interaction-1",
				client: firstClient.transport,
			});
			first.start();
			await vi.waitFor(() => expect(first.getSnapshot().phase).toBe("ready"));
			await expect(first.send("original input")).rejects.toThrow(
				"response lost",
			);
			const original = [...storedSubmissions.values()][0];
			first.stop();
			const secondClient = client();
			const authority = testDureBackendRouteAuthority(
				scenario === "different-backend" ? "foreign" : "backend",
				"two",
			);
			const initial = read();
			if (initial.type !== "page") throw new Error("expected page");
			vi.mocked(secondClient.transport.inspect).mockResolvedValue({
				backend: authority.backend,
				routeAuthority: authority,
				binding: initial.page.binding,
			});
			vi.mocked(secondClient.transport.subscribe).mockResolvedValue({
				subscriptionId: "second",
				backend: authority.backend,
				routeAuthority: authority,
				initial,
				close: secondClient.close,
			});
			vi.mocked(secondClient.transport.inspectInput).mockResolvedValue({
				kind: "turn",
				state: "accepted",
				intent:
					scenario === "different-input"
						? { ...original.request, input: "teammate input" }
						: original.request,
			});
			const reopened = new AgentChatSessionController({
				agentId: "agent-1",
				interactionSessionId: "interaction-1",
				client: secondClient.transport,
			});
			reopened.start();
			await vi.waitFor(() =>
				expect(reopened.getSnapshot().phase).toBe("ready"),
			);
			expect(reopened.getSnapshot().retryTurnAvailable).toBe(
				scenario !== "new-generation",
			);
			expect(secondClient.transport.startTurn).not.toHaveBeenCalled();
			if (scenario === "different-backend") {
				expect(secondClient.transport.inspectInput).not.toHaveBeenCalled();
				vi.mocked(secondClient.transport.startTurn).mockRejectedValue(
					new Error("original backend unavailable"),
				);
				await expect(reopened.retryTurn()).rejects.toThrow(
					"original backend unavailable",
				);
				// The retained composer input is still the person's own.
				expect(secondClient.transport.startTurn).toHaveBeenCalledWith(
					original.request,
					original.routeAuthority,
					"person",
				);
				expect([...storedSubmissions.values()]).toEqual([original]);
			} else {
				expect(secondClient.transport.inspectInput).toHaveBeenCalledWith(
					{
						schemaVersion: 1,
						interactionSessionId: "interaction-1",
						clientMessageId: original.request.clientMessageId,
					},
					authority,
				);
			}
			reopened.stop();
		},
	);

	it.each(["queued", "unconfirmed"] as const)(
		"preserves %s input after the last view lease expires",
		async (kind) => {
			const initial = read();
			if (initial.type !== "page") throw new Error("expected page fixture");
			if (kind === "queued") {
				initial.page.activeTurn = {
					turnId: "running",
					clientMessageId: "running-input",
				};
			}
			const fixture = client(initial);
			vi.mocked(fixture.transport.startTurn).mockRejectedValue(
				new Error("response lost"),
			);
			const releases: Array<() => void> = [];
			const registry = createAgentChatSessionRegistry({
				create: (input) =>
					new AgentChatSessionController({
						...input,
						client: fixture.transport,
					}),
				setTimer: (callback) => {
					releases.push(callback);
					return releases.length;
				},
				clearTimer: vi.fn(),
			});
			const identity = {
				agentId: "agent-1",
				interactionSessionId: "interaction-1",
				backendProfileId: "local",
			};
			const first = registry.acquire(identity);
			await settle();
			if (kind === "queued")
				await first.controller.queueMessage("retain this input");
			else
				await expect(
					first.controller.send("retain this input"),
				).rejects.toThrow("response lost");
			first.release();
			releases[0]();
			const reopened = registry.acquire(identity);
			await vi.waitFor(() =>
				expect(reopened.controller.getSnapshot().phase).toBe("ready"),
			);
			if (kind === "queued") {
				expect(
					reopened.controller
						.getSnapshot()
						.queuedMessages.map((input) => input.preview),
				).toEqual(["retain this input"]);
			} else {
				expect(reopened.controller.getSnapshot().retryTurnAvailable).toBe(true);
				expect(reopened.controller.getSnapshot().actionError).toBeTruthy();
				const restore = vi.fn();
				await reopened.controller.editRetryableTurn(restore);
				expect(restore).toHaveBeenCalledWith(
					"retain this input",
					expect.stringMatching(/^chat-message-/),
				);
			}
			reopened.release();
			releases[1]();
		},
	);

	it("attaches through inspect plus one subscription and detaches only the observer", async () => {
		const fixture = client();
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		await settle();
		expect(controller.getSnapshot().phase).toBe("ready");
		expect(fixture.transport.inspect).toHaveBeenCalledTimes(1);
		expect(fixture.transport.subscribe).toHaveBeenCalledTimes(1);

		controller.stop();
		await settle();
		expect(fixture.close).toHaveBeenCalledTimes(1);
		expect(controller.getSnapshot().phase).toBe("detached");
	});

	it("reads older provider history for its own conversation from its own backend", async () => {
		const initial = read();
		if (initial.type !== "page") throw new Error("expected page fixture");
		initial.page.binding.providerConversationRef = "conversation-1";
		const fixture = client(initial);
		const activity = {
			schemaVersion: 1 as const,
			provider: "claude",
			conversationId: "conversation-1",
			historyComplete: true,
			finalResponse: null,
			entries: [{ role: "user" as const, text: "earlier" }],
		};
		vi.mocked(fixture.transport.readProviderHistory).mockResolvedValueOnce(
			activity,
		);
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		await settle();

		expect(
			await controller.readProviderHistory({ before: 900, after: 400 }),
		).toEqual(activity);
		expect(fixture.transport.readProviderHistory).toHaveBeenCalledWith(
			initial.page.binding,
			{ before: 900, after: 400 },
			ROUTE_AUTHORITY,
		);
	});

	it("loads every older page from the retained oldest cursor", async () => {
		const initial = read();
		if (initial.type !== "page") throw new Error("expected page fixture");
		initial.page.rows = [messageRow(5), messageRow(6)];
		initial.page.finalCursor.sequence = 6;
		initial.page.hasMore = true;
		const fixture = client(initial);
		vi.mocked(fixture.transport.read)
			.mockResolvedValueOnce({
				backend: { id: "backend", generation: "one" },
				routeAuthority: ROUTE_AUTHORITY,
				read: {
					type: "page",
					page: {
						...initial.page,
						rows: [messageRow(3), messageRow(4)],
						finalCursor: { epoch: "timeline-1", sequence: 3 },
						hasMore: true,
					},
				},
			})
			.mockResolvedValueOnce({
				backend: { id: "backend", generation: "one" },
				routeAuthority: ROUTE_AUTHORITY,
				read: {
					type: "page",
					page: {
						...initial.page,
						rows: [messageRow(1), messageRow(2)],
						finalCursor: { epoch: "timeline-1", sequence: 1 },
						hasMore: false,
					},
				},
			});
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		await settle();

		await controller.loadOlder();
		await controller.loadOlder();

		expect(
			vi.mocked(fixture.transport.read).mock.calls.map(([request]) => ({
				direction: request.direction,
				cursor: request.cursor?.sequence,
			})),
		).toEqual([
			{ direction: "before", cursor: 5 },
			{ direction: "before", cursor: 3 },
		]);
		expect(
			controller.getSnapshot().page?.rows.map((row) => row.cursor.sequence),
		).toEqual([1, 2, 3, 4, 5, 6]);
		expect(controller.getSnapshot()).toMatchObject({
			loadingOlder: false,
			page: { hasMore: false, finalCursor: { sequence: 6 } },
		});
	});

	it("retains explicitly loaded history when the transcript crosses the tail cap", async () => {
		const initial = read();
		if (initial.type !== "page") throw new Error("expected page fixture");
		initial.page.rows = [messageRow(127), messageRow(128)];
		initial.page.finalCursor.sequence = 128;
		initial.page.hasMore = true;
		const fixture = client(initial);
		vi.mocked(fixture.transport.read)
			.mockResolvedValueOnce({
				backend: { id: "backend", generation: "one" },
				routeAuthority: ROUTE_AUTHORITY,
				read: {
					type: "page",
					page: {
						...initial.page,
						rows: Array.from({ length: 126 }, (_, index) =>
							messageRow(index + 1),
						),
						finalCursor: { epoch: "timeline-1", sequence: 1 },
						hasMore: false,
					},
				},
			})
			.mockResolvedValueOnce({
				backend: { id: "backend", generation: "one" },
				routeAuthority: ROUTE_AUTHORITY,
				read: delta(129),
			});
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		await settle();

		await controller.loadOlder();
		fixture.invalidation()?.({
			kind: "changed",
			interactionSessionId: "interaction-1",
			timelineCursor: { epoch: "timeline-1", sequence: 129 },
			kinds: ["timeline"],
		});
		await vi.waitFor(() =>
			expect(controller.getSnapshot().page?.finalCursor.sequence).toBe(129),
		);

		const page = controller.getSnapshot().page;
		expect(page?.rows).toHaveLength(129);
		expect(page?.rows[0]?.cursor.sequence).toBe(1);
	});

	it("coalesces older loads and rebases them over a concurrent live refresh", async () => {
		const initial = read();
		if (initial.type !== "page") throw new Error("expected page fixture");
		initial.page.rows = Array.from({ length: 128 }, (_, index) =>
			messageRow(index + 129),
		);
		initial.page.finalCursor.sequence = 256;
		initial.page.hasMore = true;
		const fixture = client(initial);
		let resolveOlder:
			| ((value: Awaited<ReturnType<typeof fixture.transport.read>>) => void)
			| undefined;
		let afterPage = 0;
		vi.mocked(fixture.transport.read).mockImplementation(async (request) => {
			if (request.direction === "before") {
				return await new Promise((resolve) => {
					resolveOlder = resolve;
				});
			}
			const read =
				afterPage === 0
					? deltaRange(257, 384, true)
					: afterPage === 1
						? deltaRange(385, 512)
						: delta(513);
			afterPage += 1;
			return {
				backend: { id: "backend", generation: "one" },
				routeAuthority: ROUTE_AUTHORITY,
				read,
			};
		});
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		await settle();

		const first = controller.loadOlder();
		const second = controller.loadOlder();
		expect(first).toBe(second);
		expect(controller.getSnapshot().loadingOlder).toBe(true);
		fixture.invalidation()?.({
			kind: "changed",
			interactionSessionId: "interaction-1",
			timelineCursor: { epoch: "timeline-1", sequence: 257 },
			kinds: ["timeline"],
		});
		await vi.waitFor(() =>
			expect(controller.getSnapshot().page?.finalCursor.sequence).toBe(512),
		);
		expect(fixture.transport.read).toHaveBeenCalledTimes(3);
		resolveOlder?.({
			backend: { id: "backend", generation: "one" },
			routeAuthority: ROUTE_AUTHORITY,
			read: {
				type: "page",
				page: {
					...initial.page,
					rows: Array.from({ length: 128 }, (_, index) =>
						messageRow(index + 1),
					),
					finalCursor: { epoch: "timeline-1", sequence: 1 },
					hasMore: false,
				},
			},
		});
		await Promise.all([first, second]);
		const merged = controller.getSnapshot().page;
		expect(merged?.rows).toHaveLength(512);
		expect(merged?.rows[0]?.cursor.sequence).toBe(1);
		expect(merged?.rows[merged.rows.length - 1]?.cursor.sequence).toBe(512);

		fixture.invalidation()?.({
			kind: "changed",
			interactionSessionId: "interaction-1",
			timelineCursor: { epoch: "timeline-1", sequence: 513 },
			kinds: ["timeline"],
		});
		await vi.waitFor(() =>
			expect(controller.getSnapshot().page?.finalCursor.sequence).toBe(513),
		);
		expect(controller.getSnapshot().page?.rows).toHaveLength(513);
		expect(controller.getSnapshot().page?.rows[0]?.cursor.sequence).toBe(1);
	});

	it("discards a reset before page and reconnects from an authoritative tail", async () => {
		const initial = read();
		if (initial.type !== "page") throw new Error("expected page fixture");
		initial.page.rows = [messageRow(3), messageRow(4)];
		initial.page.finalCursor.sequence = 4;
		initial.page.hasMore = true;
		const fixture = client(initial);
		vi.mocked(fixture.transport.read).mockResolvedValueOnce({
			backend: { id: "backend", generation: "one" },
			routeAuthority: ROUTE_AUTHORITY,
			read: {
				type: "reset",
				binding: initial.page.binding,
				reason: "stale_cursor",
			},
		});
		const timers: Array<() => void> = [];
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
			setTimer: (callback) => {
				timers.push(callback);
				return timers.length;
			},
			clearTimer: vi.fn(),
		});
		controller.start();
		await settle();

		await controller.loadOlder();

		expect(
			controller.getSnapshot().page?.rows.map((row) => row.cursor.sequence),
		).toEqual([3, 4]);
		expect(controller.getSnapshot()).toMatchObject({
			loadingOlder: false,
			reconnecting: true,
			error: "agent_chat_timeline_reset_required",
		});
		timers.shift()?.();
		await vi.waitFor(() =>
			expect(fixture.transport.subscribe).toHaveBeenCalledTimes(2),
		);
		expect(controller.getSnapshot()).toMatchObject({
			phase: "ready",
			reconnecting: false,
		});
	});

	it("rebases a pending live refresh over history that finishes first", async () => {
		const initial = read();
		if (initial.type !== "page") throw new Error("expected page fixture");
		initial.page.rows = [messageRow(5), messageRow(6)];
		initial.page.finalCursor.sequence = 6;
		initial.page.hasMore = true;
		const fixture = client(initial);
		let resolveAfter:
			| ((value: Awaited<ReturnType<typeof fixture.transport.read>>) => void)
			| undefined;
		vi.mocked(fixture.transport.read).mockImplementation(async (request) => {
			if (request.direction === "after") {
				return await new Promise((resolve) => {
					resolveAfter = resolve;
				});
			}
			return {
				backend: { id: "backend", generation: "one" },
				routeAuthority: ROUTE_AUTHORITY,
				read: {
					type: "page",
					page: {
						...initial.page,
						rows: [messageRow(3), messageRow(4)],
						finalCursor: { epoch: "timeline-1", sequence: 3 },
						hasMore: false,
					},
				},
			};
		});
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		await settle();
		fixture.invalidation()?.({
			kind: "changed",
			interactionSessionId: "interaction-1",
			timelineCursor: { epoch: "timeline-1", sequence: 7 },
			kinds: ["timeline"],
		});
		await vi.waitFor(() =>
			expect(fixture.transport.read).toHaveBeenCalledTimes(1),
		);
		await controller.loadOlder();
		expect(
			controller.getSnapshot().page?.rows.map((row) => row.cursor.sequence),
		).toEqual([3, 4, 5, 6]);

		resolveAfter?.({
			backend: { id: "backend", generation: "one" },
			routeAuthority: ROUTE_AUTHORITY,
			read: delta(7),
		});
		await vi.waitFor(() =>
			expect(controller.getSnapshot().page?.finalCursor.sequence).toBe(7),
		);
		expect(
			controller.getSnapshot().page?.rows.map((row) => row.cursor.sequence),
		).toEqual([3, 4, 5, 6, 7]);
	});

	it("ignores a stale refresh rejection after a newer connection is ready", async () => {
		const fixture = client();
		let rejectRefresh: ((error: Error) => void) | undefined;
		vi.mocked(fixture.transport.read).mockImplementation(
			async () =>
				await new Promise((_, reject) => {
					rejectRefresh = reject;
				}),
		);
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		await settle();
		fixture.invalidation()?.({
			kind: "changed",
			interactionSessionId: "interaction-1",
			timelineCursor: { epoch: "timeline-1", sequence: 1 },
			kinds: ["timeline"],
		});
		await vi.waitFor(() =>
			expect(fixture.transport.read).toHaveBeenCalledTimes(1),
		);

		controller.retryConnection();
		await vi.waitFor(() =>
			expect(fixture.transport.subscribe).toHaveBeenCalledTimes(2),
		);
		expect(fixture.close).toHaveBeenCalledTimes(1);
		rejectRefresh?.(new Error("stale refresh failed"));
		await settle();

		expect(fixture.close).toHaveBeenCalledTimes(1);
		expect(controller.getSnapshot()).toMatchObject({
			phase: "ready",
			reconnecting: false,
			error: undefined,
		});
	});

	it.each(["claude", "codex"])(
		"continues exact %s recovery through bounded reconnect backoff",
		async (providerId) => {
			const initial = read(providerId);
			if (initial.type !== "page") throw new Error("expected page fixture");
			const fixture = client(initial);
			vi.mocked(fixture.transport.subscribe)
				.mockRejectedValueOnce(runtimeUnavailable())
				.mockRejectedValueOnce(runtimeUnavailable());
			vi.mocked(fixture.transport.recover)
				.mockRejectedValueOnce(new Error("host still unavailable"))
				.mockResolvedValueOnce(initial.page.binding);
			const timers: Array<() => void> = [];
			const setTimer = vi.fn((callback: () => void) => {
				timers.push(callback);
				return timers.length;
			});
			const controller = new AgentChatSessionController({
				agentId: "agent-1",
				interactionSessionId: "interaction-1",
				client: fixture.transport,
				setTimer,
				clearTimer: vi.fn(),
			});

			controller.start();
			await vi.waitFor(() =>
				expect(controller.getSnapshot().error).toBe("host still unavailable"),
			);
			expect(controller.getSnapshot().phase).toBe("connecting");
			expect(controller.getSnapshot().reconnecting).toBe(true);
			expect(fixture.transport.recover).toHaveBeenCalledTimes(1);
			expect(fixture.transport.recover).toHaveBeenCalledWith(
				initial.page.binding,
				ROUTE_AUTHORITY,
			);
			expect(fixture.transport.subscribe).toHaveBeenCalledTimes(1);
			expect(setTimer).toHaveBeenCalledTimes(1);

			timers.shift()?.();
			await vi.waitFor(() =>
				expect(controller.getSnapshot().phase).toBe("ready"),
			);
			expect(fixture.transport.recover).toHaveBeenCalledTimes(2);
			expect(fixture.transport.recover).toHaveBeenNthCalledWith(
				2,
				initial.page.binding,
				ROUTE_AUTHORITY,
			);
			expect(fixture.transport.inspect).toHaveBeenCalledTimes(3);
			expect(fixture.transport.subscribe).toHaveBeenCalledTimes(3);
			expect(setTimer).toHaveBeenCalledTimes(1);
		},
	);

	it("reobserves a newer stable binding after exact recovery fails", async () => {
		const initial = read("codex");
		const replacement = read("codex");
		if (initial.type !== "page" || replacement.type !== "page") {
			throw new Error("expected page fixture");
		}
		initial.page.activeTurn = {
			turnId: "turn-1",
			clientMessageId: "message-1",
		};
		replacement.page.binding = {
			...replacement.page.binding,
			runtime: {
				runtimeGeneration: "runtime-2",
				providerEpoch: "query-2",
			},
			bindingRevision: 2,
			updatedAtMs: 2,
		};
		const fixture = client(initial);
		vi.mocked(fixture.transport.interruptTurn).mockRejectedValueOnce(
			runtimeUnavailable(),
		);
		vi.mocked(fixture.transport.recover).mockRejectedValue(
			runtimeUnavailable(),
		);
		const timers: Array<() => void> = [];
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
			setTimer: (callback) => {
				timers.push(callback);
				return timers.length;
			},
			clearTimer: vi.fn(),
		});

		controller.start();
		await settle();
		vi.mocked(fixture.transport.inspect).mockResolvedValue({
			backend: { id: "backend", generation: "one" },
			routeAuthority: ROUTE_AUTHORITY,
			binding: replacement.page.binding,
		});
		vi.mocked(fixture.transport.subscribe).mockResolvedValue({
			subscriptionId: "subscription-2",
			backend: { id: "backend", generation: "one" },
			routeAuthority: ROUTE_AUTHORITY,
			initial: replacement,
			close: fixture.close,
		});
		await expect(controller.interrupt()).rejects.toMatchObject({
			code: "agent_conversation_runtime_unavailable",
		});
		await vi.waitFor(() => expect(timers).toHaveLength(1));
		expect(controller.getSnapshot()).toMatchObject({
			phase: "connecting",
			reconnecting: true,
			activeTurn: undefined,
		});

		timers.shift()?.();
		await vi.waitFor(() =>
			expect(controller.getSnapshot()).toMatchObject({
				phase: "ready",
				reconnecting: false,
				activeTurn: undefined,
				actionError: undefined,
			}),
		);
		expect(
			controller.getSnapshot().page?.binding.runtime.runtimeGeneration,
		).toBe("runtime-2");
		expect(fixture.transport.inspect).toHaveBeenCalledTimes(2);
		expect(fixture.transport.recover).toHaveBeenCalledTimes(1);
	});

	it("keeps an exact terminal recovery failure available for explicit retry", async () => {
		const initial = read("codex");
		if (initial.type !== "page") throw new Error("expected page fixture");
		const fixture = client(initial);
		vi.mocked(fixture.transport.subscribe).mockRejectedValueOnce(
			runtimeUnavailable(),
		);
		vi.mocked(fixture.transport.recover).mockRejectedValueOnce(
			terminalProviderFailure(),
		);
		const setTimer = vi.fn(() => 1);
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
			setTimer,
			clearTimer: vi.fn(),
		});

		controller.start();
		await vi.waitFor(() =>
			expect(controller.getSnapshot().error).toBe("provider failed"),
		);
		expect(controller.getSnapshot().phase).toBe("error");
		expect(controller.getSnapshot().reconnecting).toBe(false);
		expect(setTimer).not.toHaveBeenCalled();
	});

	it("reobserves the authoritative binding when recovery loses a concurrent replacement", async () => {
		const initial = read();
		const replacement = read();
		if (initial.type !== "page" || replacement.type !== "page") {
			throw new Error("expected page fixture");
		}
		replacement.page.binding = {
			...replacement.page.binding,
			runtime: {
				runtimeGeneration: "runtime-2",
				providerEpoch: "query-2",
			},
			bindingRevision: 2,
			updatedAtMs: 2,
		};
		const fixture = client(initial);
		vi.mocked(fixture.transport.inspect)
			.mockResolvedValueOnce({
				backend: { id: "backend", generation: "one" },
				routeAuthority: ROUTE_AUTHORITY,
				binding: initial.page.binding,
			})
			.mockResolvedValueOnce({
				backend: { id: "backend", generation: "one" },
				routeAuthority: ROUTE_AUTHORITY,
				binding: replacement.page.binding,
			});
		vi.mocked(fixture.transport.subscribe)
			.mockRejectedValueOnce(runtimeUnavailable())
			.mockResolvedValueOnce({
				subscriptionId: "subscription-2",
				backend: { id: "backend", generation: "one" },
				routeAuthority: ROUTE_AUTHORITY,
				initial: replacement,
				close: fixture.close,
			});
		vi.mocked(fixture.transport.recover).mockRejectedValueOnce(
			recoveryConflict(),
		);
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
			setTimer: vi.fn(() => 1),
			clearTimer: vi.fn(),
		});

		controller.start();

		await vi.waitFor(() =>
			expect(
				controller.getSnapshot().page?.binding.runtime.runtimeGeneration,
			).toBe("runtime-2"),
		);
		expect(controller.getSnapshot()).toMatchObject({
			phase: "ready",
			reconnecting: false,
			error: undefined,
		});
		expect(fixture.transport.inspect).toHaveBeenCalledTimes(2);
		expect(fixture.transport.recover).toHaveBeenCalledTimes(1);
		expect(fixture.transport.subscribe).toHaveBeenCalledTimes(2);
	});

	it("reobserves after an inspect-to-subscribe generation race", async () => {
		const initial = read();
		const replacement = read();
		if (initial.type !== "page" || replacement.type !== "page") {
			throw new Error("expected page fixture");
		}
		replacement.page.binding = {
			...replacement.page.binding,
			runtime: {
				runtimeGeneration: "runtime-2",
				providerEpoch: "query-2",
			},
			bindingRevision: 2,
			updatedAtMs: 2,
		};
		const fixture = client(initial);
		vi.mocked(fixture.transport.inspect)
			.mockResolvedValueOnce({
				backend: { id: "backend", generation: "one" },
				routeAuthority: ROUTE_AUTHORITY,
				binding: initial.page.binding,
			})
			.mockResolvedValueOnce({
				backend: { id: "backend", generation: "one" },
				routeAuthority: ROUTE_AUTHORITY,
				binding: replacement.page.binding,
			});
		vi.mocked(fixture.transport.subscribe)
			.mockRejectedValueOnce(staleGeneration())
			.mockResolvedValueOnce({
				subscriptionId: "subscription-2",
				backend: { id: "backend", generation: "one" },
				routeAuthority: ROUTE_AUTHORITY,
				initial: replacement,
				close: fixture.close,
			});
		const timers: Array<() => void> = [];
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
			setTimer: (callback) => {
				timers.push(callback);
				return timers.length;
			},
			clearTimer: vi.fn(),
		});

		controller.start();
		await vi.waitFor(() => expect(timers).toHaveLength(1));
		timers.shift()?.();
		await vi.waitFor(() =>
			expect(
				controller.getSnapshot().page?.binding.runtime.runtimeGeneration,
			).toBe("runtime-2"),
		);
		expect(controller.getSnapshot()).toMatchObject({
			phase: "ready",
			reconnecting: false,
			error: undefined,
		});
		expect(fixture.transport.inspect).toHaveBeenCalledTimes(2);
		expect(fixture.transport.subscribe).toHaveBeenCalledTimes(2);
	});

	it("keeps a reconnecting transcript visible without admitting stale turns", async () => {
		const initial = read();
		if (initial.type !== "page") throw new Error("expected page fixture");
		initial.page.rows = [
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
		initial.page.activeTurn = {
			turnId: "turn-1",
			clientMessageId: "message-1",
		};
		initial.page.finalCursor.sequence = 1;
		const fixture = client(initial);
		vi.mocked(fixture.transport.recover).mockRejectedValueOnce(
			new Error("host still unavailable"),
		);
		const setTimer = vi.fn(() => 1);
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
			setTimer,
			clearTimer: vi.fn(),
		});

		controller.start();
		await vi.waitFor(() =>
			expect(controller.getSnapshot().phase).toBe("ready"),
		);
		vi.mocked(fixture.transport.subscribe).mockRejectedValueOnce(
			runtimeUnavailable(),
		);

		controller.retryConnection();
		await vi.waitFor(() =>
			expect(controller.getSnapshot().error).toBe("host still unavailable"),
		);
		expect(controller.getSnapshot().page).toEqual(initial.page);
		expect(controller.getSnapshot().phase).toBe("connecting");
		expect(controller.getSnapshot().reconnecting).toBe(true);
		expect(controller.getSnapshot().activeTurn).toBeUndefined();
		expect(setTimer).toHaveBeenCalledTimes(1);
		await expect(controller.send("stale turn")).rejects.toThrow(
			"agent_chat_binding_unavailable",
		);
		await expect(controller.retryTurn()).rejects.toThrow(
			"agent_chat_binding_unavailable",
		);
		await expect(controller.answerPending("request-1", {})).rejects.toThrow(
			"agent_chat_binding_unavailable",
		);
		expect(fixture.transport.startTurn).not.toHaveBeenCalled();
		expect(fixture.transport.answerPending).not.toHaveBeenCalled();
	});

	it("sends the exact inspected binding without a stale pre-effect re-inspect", async () => {
		const initial = read();
		if (initial.type !== "page") throw new Error("expected page fixture");
		const fixture = client(initial);
		vi.mocked(fixture.transport.recover).mockRejectedValue(
			new Error("host still unavailable"),
		);
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
			setTimer: vi.fn(() => 1),
			clearTimer: vi.fn(),
		});

		const currentBinding = {
			...initial.page.binding,
			executionProfile: {
				kind: "credential_reference" as const,
				reference_id: "account-current",
				credential_generation: "credential-current",
			},
			runtime: {
				runtimeGeneration: "runtime-current",
				providerEpoch: "query-current",
			},
			bindingRevision: 2,
			updatedAtMs: 2,
		};
		vi.mocked(fixture.transport.subscribe).mockImplementationOnce(async () => {
			vi.mocked(fixture.transport.inspect).mockResolvedValue({
				backend: { id: "backend", generation: "one" },
				routeAuthority: ROUTE_AUTHORITY,
				binding: currentBinding,
			});
			throw runtimeUnavailable();
		});

		controller.start();
		await vi.waitFor(() =>
			expect(fixture.transport.recover).toHaveBeenCalledTimes(1),
		);
		expect(fixture.transport.inspect).toHaveBeenCalledTimes(1);
		expect(fixture.transport.recover).toHaveBeenCalledWith(
			initial.page.binding,
			ROUTE_AUTHORITY,
		);
	});

	it("backs off without recursive recovery when the recovery resubscribe still fails", async () => {
		const initial = read("codex");
		if (initial.type !== "page") throw new Error("expected page fixture");
		const fixture = client(initial);
		vi.mocked(fixture.transport.subscribe).mockRejectedValue(
			runtimeUnavailable(),
		);
		const setTimer = vi.fn(() => 1);
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
			setTimer,
			clearTimer: vi.fn(),
		});

		controller.start();
		await vi.waitFor(() => expect(setTimer).toHaveBeenCalledTimes(1));
		expect(controller.getSnapshot().error).toBe("runtime unavailable");
		expect(controller.getSnapshot().phase).toBe("connecting");
		expect(controller.getSnapshot().reconnecting).toBe(true);
		expect(fixture.transport.recover).toHaveBeenCalledTimes(1);
		expect(fixture.transport.subscribe).toHaveBeenCalledTimes(2);
		expect(setTimer).toHaveBeenCalledTimes(1);
	});

	it("fences recovery continuations after the pane stops", async () => {
		const initial = read("codex");
		if (initial.type !== "page") throw new Error("expected page fixture");
		const binding = initial.page.binding;
		const fixture = client(initial);
		vi.mocked(fixture.transport.subscribe).mockRejectedValueOnce(
			runtimeUnavailable(),
		);
		let finishRecovery: ((recovered: typeof binding) => void) | undefined;
		vi.mocked(fixture.transport.recover).mockImplementationOnce(
			() =>
				new Promise((resolve) => {
					finishRecovery = resolve;
				}),
		);
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});

		controller.start();
		await vi.waitFor(() =>
			expect(fixture.transport.recover).toHaveBeenCalledTimes(1),
		);
		controller.stop();
		finishRecovery?.(binding);
		await settle();

		expect(controller.getSnapshot().phase).toBe("detached");
		expect(fixture.transport.inspect).toHaveBeenCalledTimes(1);
		expect(fixture.transport.subscribe).toHaveBeenCalledTimes(1);
	});

	it("retries a response-loss turn with the same intent and original route", async () => {
		const fixture = client();
		vi.mocked(fixture.transport.startTurn)
			.mockRejectedValueOnce(new Error("response lost"))
			.mockResolvedValueOnce("accepted");
		let nextId = 0;
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
			now: () => 10,
			id: (scope) => `${scope}-${++nextId}`,
		});
		controller.start();
		await settle();
		await expect(controller.send("hello")).rejects.toThrow("response lost");
		expect(controller.getSnapshot().retryTurnAvailable).toBe(true);
		const routeB = testDureBackendRouteAuthority("backend-b", "two");
		const replacement = read();
		if (replacement.type !== "page") throw new Error("expected page fixture");
		vi.mocked(fixture.transport.inspect).mockResolvedValue({
			backend: { id: "backend-b", generation: "two" },
			routeAuthority: routeB,
			binding: replacement.page.binding,
		});
		vi.mocked(fixture.transport.subscribe).mockResolvedValue({
			subscriptionId: "subscription-2",
			backend: { id: "backend-b", generation: "two" },
			routeAuthority: routeB,
			initial: replacement,
			close: fixture.close,
		});
		controller.retryConnection();
		await vi.waitFor(() =>
			expect(fixture.transport.subscribe).toHaveBeenCalledTimes(2),
		);
		await controller.retryTurn();
		const calls = vi.mocked(fixture.transport.startTurn).mock.calls;
		expect(calls[0]?.[0]).toEqual(calls[1]?.[0]);
		expect(calls[0]?.[1]).toEqual(ROUTE_AUTHORITY);
		expect(calls[1]?.[1]).toEqual(ROUTE_AUTHORITY);
		expect(controller.getSnapshot().retryTurnAvailable).toBe(false);
	});

	it("reobserves the selected route after an exact turn refusal without replaying the effect", async () => {
		const fixture = client();
		const routeB = testDureBackendRouteAuthority("backend-b", "two");
		let routeAEffects = 0;
		let routeBEffects = 0;
		vi.mocked(fixture.transport.startTurn).mockImplementation(
			async (_request, routeAuthority) => {
				if (routeAuthority.backend.id === "backend-b") {
					routeBEffects += 1;
					return "accepted";
				}
				routeAEffects += 1;
				throw authorityChanged();
			},
		);
		let nextId = 0;
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
			now: () => 10,
			id: (scope) => `${scope}-${++nextId}`,
			setTimer: vi.fn(() => 1),
			clearTimer: vi.fn(),
		});
		controller.start();
		await settle();

		const replacement = read();
		if (replacement.type !== "page") throw new Error("expected page fixture");
		vi.mocked(fixture.transport.inspect).mockResolvedValue({
			backend: { id: "backend-b", generation: "two" },
			routeAuthority: routeB,
			binding: replacement.page.binding,
		});
		vi.mocked(fixture.transport.subscribe).mockResolvedValue({
			subscriptionId: "subscription-2",
			backend: { id: "backend-b", generation: "two" },
			routeAuthority: routeB,
			initial: replacement,
			close: fixture.close,
		});

		await expect(controller.send("original input")).rejects.toMatchObject({
			failure: { kind: "authority_changed" },
		});
		await vi.waitFor(() =>
			expect(fixture.transport.subscribe).toHaveBeenCalledTimes(2),
		);
		expect(routeAEffects).toBe(1);
		expect(routeBEffects).toBe(0);
		expect(controller.getSnapshot()).toMatchObject({
			phase: "ready",
			reconnecting: false,
			retryTurnAvailable: true,
		});

		let restored: string | undefined;
		await controller.editRetryableTurn((input) => {
			restored = input;
		});
		expect(restored).toBe("original input");
		expect(controller.getSnapshot()).toMatchObject({
			retryTurnAvailable: false,
		});

		await controller.send(restored ?? "");
		expect(routeBEffects).toBe(1);
		const calls = vi.mocked(fixture.transport.startTurn).mock.calls;
		expect(calls[1]?.[0]).toMatchObject({ input: "original input" });
		expect(calls[1]?.[0].clientMessageId).not.toBe(
			calls[0]?.[0].clientMessageId,
		);
		expect(calls[1]?.[0].turnId).not.toBe(calls[0]?.[0].turnId);
		expect(calls[1]?.[1]).toEqual(routeB);
	});

	it.each(["interrupt", "steer"] as const)(
		"keeps the running turn and queued input after a failed %s command until canonical termination",
		async (action) => {
			const initial = read();
			if (initial.type !== "page") throw new Error("expected page fixture");
			initial.page.rows = [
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
			initial.page.activeTurn = {
				turnId: "turn-1",
				clientMessageId: "message-1",
			};
			initial.page.finalCursor.sequence = 1;
			const fixture = client(initial);
			vi.mocked(fixture.transport.interruptTurn).mockRejectedValue(
				terminalProviderFailure(),
			);
			vi.mocked(fixture.transport.steerTurn).mockRejectedValue(
				terminalProviderFailure(),
			);
			let observed = initial;
			vi.mocked(fixture.transport.read).mockImplementation(async (request) => ({
				backend: { id: "backend", generation: "one" },
				routeAuthority: ROUTE_AUTHORITY,
				read: fixture.project(observed, request),
			}));
			const controller = new AgentChatSessionController({
				agentId: "agent-1",
				interactionSessionId: "interaction-1",
				client: fixture.transport,
			});
			controller.start();
			await settle();
			expect(controller.getSnapshot().activeTurn).toBeTruthy();

			await controller.queueMessage("pull 먼저");
			await settle();
			expect(fixture.transport.startTurn).not.toHaveBeenCalled();

			await expect(
				action === "interrupt"
					? controller.interrupt()
					: controller.send("change direction"),
			).rejects.toMatchObject({
				code: "agent_conversation_provider_failed",
			});
			await settle();

			expect(controller.getSnapshot().activeTurn).toEqual(
				initial.page.activeTurn,
			);
			expect(
				controller.getSnapshot().queuedMessages.map((input) => input.preview),
			).toEqual(["pull 먼저"]);
			expect(fixture.transport.startTurn).not.toHaveBeenCalled();
			fixture.invalidation()?.({
				kind: "changed",
				interactionSessionId: "interaction-1",
				timelineCursor: initial.page.finalCursor,
				kinds: ["timeline"],
			});
			await vi.waitFor(() =>
				expect(fixture.transport.read).toHaveBeenCalledTimes(2),
			);
			expect(controller.getSnapshot().activeTurn).toEqual(
				initial.page.activeTurn,
			);
			expect(fixture.transport.startTurn).not.toHaveBeenCalled();

			const ended = read();
			if (ended.type !== "page") throw new Error("expected page fixture");
			ended.page.rows = [
				{
					cursor: { epoch: "timeline-1", sequence: 3 },
					item: {
						...initial.page.rows[0].item,
						itemId: "turn-failed",
						body: {
							type: "lifecycle",
							state: "turn_failed",
							detail: "runtime_exited",
						},
						createdAtMs: 3,
					},
				},
			];
			ended.page.finalCursor.sequence = 3;
			observed = ended;
			fixture.invalidation()?.({
				kind: "changed",
				interactionSessionId: "interaction-1",
				timelineCursor: ended.page.finalCursor,
				kinds: ["timeline"],
			});
			await vi.waitFor(() =>
				expect(controller.getSnapshot().activeTurn).toBeUndefined(),
			);
			expect(fixture.transport.startTurn).not.toHaveBeenCalled();
			expect(
				controller.getSnapshot().queuedMessages.map((input) => input.preview),
			).toEqual(["pull 먼저"]);
			expect(fixture.transport.enqueueTurn).toHaveBeenCalledTimes(1);
			controller.stop();
		},
	);

	it("recovers the exact runtime after an active-turn command reports it unavailable", async () => {
		const initial = read("codex");
		if (initial.type !== "page") throw new Error("expected page fixture");
		initial.page.rows = [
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
		initial.page.activeTurn = {
			turnId: "turn-1",
			clientMessageId: "message-1",
		};
		initial.page.finalCursor.sequence = 1;
		const recovered = read("codex");
		if (recovered.type !== "page") throw new Error("expected page fixture");
		recovered.page.rows = [
			...initial.page.rows,
			{
				cursor: { epoch: "timeline-1", sequence: 2 },
				item: {
					itemId: "turn-failed",
					turnId: "turn-1",
					clientMessageId: "message-1",
					providerMessageId: null,
					body: {
						type: "lifecycle",
						state: "turn_failed",
						detail: "runtime_recovered",
					},
					createdAtMs: 2,
				},
			},
		];
		recovered.page.finalCursor.sequence = 2;
		const fixture = client(initial);
		vi.mocked(fixture.transport.interruptTurn).mockRejectedValueOnce(
			runtimeUnavailable(),
		);
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		await settle();
		expect(controller.getSnapshot().activeTurn).toEqual(
			initial.page.activeTurn,
		);
		vi.mocked(fixture.transport.subscribe).mockResolvedValueOnce({
			subscriptionId: "subscription-recovered",
			backend: { id: "backend", generation: "one" },
			routeAuthority: ROUTE_AUTHORITY,
			initial: recovered,
			close: fixture.close,
		});

		await expect(controller.interrupt()).rejects.toMatchObject({
			code: "agent_conversation_runtime_unavailable",
		});

		await vi.waitFor(() =>
			expect(fixture.transport.recover).toHaveBeenCalledWith(
				initial.page.binding,
				ROUTE_AUTHORITY,
			),
		);
		await vi.waitFor(() =>
			expect(controller.getSnapshot()).toMatchObject({
				phase: "ready",
				reconnecting: false,
				activeTurn: undefined,
				actionError: undefined,
			}),
		);
		expect(fixture.transport.startTurn).not.toHaveBeenCalled();
	});

	it("reobserves answer and interrupt authority refusals without replaying either effect", async () => {
		const initial = read();
		if (initial.type !== "page") throw new Error("expected page fixture");
		initial.page.pendingRequests = [
			{
				interactionSessionId: "interaction-1",
				runtime: initial.page.binding.runtime,
				request: {
					requestId: "request-1",
					kind: "permission",
					turnId: "turn-1",
					clientMessageId: "message-1",
					payload: { tool: "Bash" },
					createdAtMs: 1,
				},
			},
		];
		initial.page.rows = [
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
		initial.page.activeTurn = {
			turnId: "turn-1",
			clientMessageId: "message-1",
		};
		initial.page.finalCursor.sequence = 1;
		const fixture = client(initial);
		const routeB = testDureBackendRouteAuthority("backend-b", "two");
		const routeC = testDureBackendRouteAuthority("backend-c", "three");
		vi.mocked(fixture.transport.answerPending).mockRejectedValue(
			authorityChanged(),
		);
		vi.mocked(fixture.transport.interruptTurn).mockRejectedValue(
			authorityChanged(),
		);
		const setTimer = vi.fn(() => 1);
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
			setTimer,
			clearTimer: vi.fn(),
		});
		controller.start();
		await settle();

		vi.mocked(fixture.transport.inspect).mockResolvedValue({
			backend: { id: "backend-b", generation: "two" },
			routeAuthority: routeB,
			binding: initial.page.binding,
		});
		vi.mocked(fixture.transport.subscribe).mockResolvedValue({
			subscriptionId: "subscription-2",
			backend: { id: "backend-b", generation: "two" },
			routeAuthority: routeB,
			initial,
			close: fixture.close,
		});
		await expect(
			controller.answerPending("request-1", { decision: "allow" }),
		).rejects.toMatchObject({ failure: { kind: "authority_changed" } });
		await vi.waitFor(() =>
			expect(fixture.transport.subscribe).toHaveBeenCalledTimes(2),
		);
		expect(fixture.transport.answerPending).toHaveBeenCalledTimes(1);
		expect(
			vi.mocked(fixture.transport.answerPending).mock.calls[0]?.[1],
		).toEqual(ROUTE_AUTHORITY);

		vi.mocked(fixture.transport.inspect).mockResolvedValue({
			backend: { id: "backend-c", generation: "three" },
			routeAuthority: routeC,
			binding: initial.page.binding,
		});
		vi.mocked(fixture.transport.subscribe).mockResolvedValue({
			subscriptionId: "subscription-3",
			backend: { id: "backend-c", generation: "three" },
			routeAuthority: routeC,
			initial,
			close: fixture.close,
		});
		await expect(controller.interrupt()).rejects.toMatchObject({
			failure: { kind: "authority_changed" },
		});
		await vi.waitFor(() =>
			expect(fixture.transport.subscribe).toHaveBeenCalledTimes(3),
		);
		expect(fixture.transport.interruptTurn).toHaveBeenCalledTimes(1);
		expect(
			vi.mocked(fixture.transport.interruptTurn).mock.calls[0]?.[1],
		).toEqual(routeB);
		expect(setTimer).not.toHaveBeenCalled();
	});

	it("retries a pending answer on its original route after reconnect", async () => {
		const initial = read();
		if (initial.type !== "page") throw new Error("expected page fixture");
		initial.page.pendingRequests = [
			{
				interactionSessionId: "interaction-1",
				runtime: initial.page.binding.runtime,
				request: {
					requestId: "request-1",
					kind: "permission",
					turnId: "turn-1",
					clientMessageId: "message-1",
					payload: { tool: "Bash" },
					createdAtMs: 1,
				},
			},
		];
		const fixture = client(initial);
		vi.mocked(fixture.transport.answerPending)
			.mockRejectedValueOnce(new Error("response lost"))
			.mockResolvedValueOnce();
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		await settle();
		await expect(
			controller.answerPending("request-1", { decision: "allow" }),
		).rejects.toThrow("response lost");

		const routeB = testDureBackendRouteAuthority("backend-b", "two");
		vi.mocked(fixture.transport.inspect).mockResolvedValue({
			backend: { id: "backend-b", generation: "two" },
			routeAuthority: routeB,
			binding: initial.page.binding,
		});
		vi.mocked(fixture.transport.subscribe).mockResolvedValue({
			subscriptionId: "subscription-2",
			backend: { id: "backend-b", generation: "two" },
			routeAuthority: routeB,
			initial,
			close: fixture.close,
		});
		controller.retryConnection();
		await vi.waitFor(() =>
			expect(fixture.transport.subscribe).toHaveBeenCalledTimes(2),
		);
		await controller.answerPending("request-1", { decision: "allow" });

		const calls = vi.mocked(fixture.transport.answerPending).mock.calls;
		expect(calls[0]?.[0]).toEqual(calls[1]?.[0]);
		expect(calls[0]?.[1]).toEqual(ROUTE_AUTHORITY);
		expect(calls[1]?.[1]).toEqual(ROUTE_AUTHORITY);
	});

	it("retries an interrupt on its original route after reconnect", async () => {
		const initial = read();
		if (initial.type !== "page") throw new Error("expected page fixture");
		initial.page.rows = [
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
		initial.page.activeTurn = {
			turnId: "turn-1",
			clientMessageId: "message-1",
		};
		initial.page.finalCursor.sequence = 1;
		const fixture = client(initial);
		vi.mocked(fixture.transport.interruptTurn)
			.mockRejectedValueOnce(new Error("response lost"))
			.mockResolvedValueOnce();
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		await settle();
		await expect(controller.interrupt()).rejects.toThrow("response lost");

		const routeB = testDureBackendRouteAuthority("backend-b", "two");
		vi.mocked(fixture.transport.inspect).mockResolvedValue({
			backend: { id: "backend-b", generation: "two" },
			routeAuthority: routeB,
			binding: initial.page.binding,
		});
		vi.mocked(fixture.transport.subscribe).mockResolvedValue({
			subscriptionId: "subscription-2",
			backend: { id: "backend-b", generation: "two" },
			routeAuthority: routeB,
			initial,
			close: fixture.close,
		});
		controller.retryConnection();
		await vi.waitFor(() =>
			expect(fixture.transport.subscribe).toHaveBeenCalledTimes(2),
		);
		await controller.interrupt();

		const calls = vi.mocked(fixture.transport.interruptTurn).mock.calls;
		expect(calls[0]?.[0]).toEqual(calls[1]?.[0]);
		expect(calls[0]?.[1]).toEqual(ROUTE_AUTHORITY);
		expect(calls[1]?.[1]).toEqual(ROUTE_AUTHORITY);
	});

	it("coalesces invalidations into a cursor-bounded durable refresh", async () => {
		const fixture = client();
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		await settle();
		fixture.invalidation()?.({
			kind: "changed",
			interactionSessionId: "interaction-1",
			timelineCursor: { epoch: "timeline-1", sequence: 1 },
			kinds: ["timeline"],
		});
		fixture.invalidation()?.({
			kind: "reset_required",
			interactionSessionId: "interaction-1",
		});
		await settle();
		expect(fixture.transport.read).toHaveBeenCalledTimes(1);
		expect(fixture.transport.read).toHaveBeenCalledWith({
			schemaVersion: 1,
			interactionSessionId: "interaction-1",
			direction: "after",
			cursor: { epoch: "timeline-1", sequence: 0 },
			limit: 128,
		});
	});

	it("reopens immediately when a reset advances the backend generation", async () => {
		const fixture = client();
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		await settle();

		fixture.invalidation()?.({
			kind: "reset_required",
			interactionSessionId: "interaction-1",
			backendReplaced: true,
		});

		await vi.waitFor(() =>
			expect(fixture.transport.subscribe).toHaveBeenCalledTimes(2),
		);
		expect(fixture.close).toHaveBeenCalledTimes(1);
		expect(fixture.transport.read).not.toHaveBeenCalled();
		expect(controller.getSnapshot()).toMatchObject({
			phase: "ready",
			reconnecting: false,
			error: undefined,
		});
	});

	it("drains a bounded delta backlog without replaying the complete tail", async () => {
		const fixture = client();
		vi.mocked(fixture.transport.read)
			.mockResolvedValueOnce({
				backend: { id: "backend", generation: "one" },
				routeAuthority: ROUTE_AUTHORITY,
				read: delta(1, true),
			})
			.mockResolvedValueOnce({
				backend: { id: "backend", generation: "one" },
				routeAuthority: ROUTE_AUTHORITY,
				read: delta(2),
			});
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		await settle();
		fixture.invalidation()?.({
			kind: "changed",
			interactionSessionId: "interaction-1",
			timelineCursor: { epoch: "timeline-1", sequence: 2 },
			kinds: ["timeline"],
		});

		await vi.waitFor(() =>
			expect(fixture.transport.read).toHaveBeenCalledTimes(2),
		);
		expect(vi.mocked(fixture.transport.read).mock.calls[1]?.[0]).toMatchObject({
			direction: "after",
			cursor: { epoch: "timeline-1", sequence: 1 },
		});
		expect(
			controller.getSnapshot().page?.rows.map((entry) => entry.cursor.sequence),
		).toEqual([1, 2]);
	});

	it("does not replay 128 durable rows for each live-text invalidation", async () => {
		const initial = read();
		if (initial.type !== "page") throw new Error("expected page fixture");
		initial.page.rows = Array.from({ length: 128 }, (_, index) =>
			messageRow(index + 1),
		);
		initial.page.finalCursor.sequence = 128;
		initial.page.hasMore = true;
		const fixture = client(initial);
		let replayedRows = 0;
		let liveRevision = 0;
		vi.mocked(fixture.transport.read).mockImplementation(async (request) => {
			const response = read();
			if (response.type !== "page") throw new Error("expected page fixture");
			response.page.finalCursor.sequence = 128;
			response.page.liveText = [
				{
					streamId: "stream-1",
					itemId: "live-1",
					kind: "assistant",
					text: `live-${++liveRevision}`,
					turnId: null,
					clientMessageId: null,
					providerMessageId: "provider-live-1",
					updatedAtMs: liveRevision,
				},
			];
			if (request.direction === "tail") {
				response.page.rows = initial.page.rows;
				replayedRows += response.page.rows.length;
			}
			return {
				backend: { id: "backend", generation: "one" },
				routeAuthority: ROUTE_AUTHORITY,
				read: response,
			};
		});
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		await settle();

		for (let index = 1; index <= 4; index += 1) {
			fixture.invalidation()?.({
				kind: "changed",
				interactionSessionId: "interaction-1",
				timelineCursor: { epoch: "timeline-1", sequence: 128 },
				kinds: ["live_text"],
			});
			await vi.waitFor(() =>
				expect(fixture.transport.read).toHaveBeenCalledTimes(index),
			);
		}

		expect(replayedRows).toBe(0);
		expect(controller.getSnapshot().page?.rows).toBe(initial.page.rows);
		expect(controller.getSnapshot().page?.liveText[0]?.text).toBe("live-4");
	});

	it("tells its views once for each event, however many steps the read takes", async () => {
		const fixture = client(read());
		let text = "";
		vi.mocked(fixture.transport.read).mockImplementation(async () => {
			const response = read();
			if (response.type !== "page") throw new Error("expected page fixture");
			response.page.liveText = [
				{
					streamId: "stream-1",
					itemId: "live-1",
					kind: "assistant",
					text,
					turnId: null,
					clientMessageId: null,
					providerMessageId: "provider-live-1",
					updatedAtMs: text.length,
				},
			];
			return {
				backend: { id: "backend", generation: "one" },
				routeAuthority: ROUTE_AUTHORITY,
				read: response,
			};
		});
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		await settle();
		const shown: (string | undefined)[] = [];
		controller.subscribe(() =>
			shown.push(controller.getSnapshot().page?.liveText[0]?.text),
		);

		for (const next of ["I read", "I read the caller"]) {
			text = next;
			fixture.invalidation()?.({
				kind: "changed",
				interactionSessionId: "interaction-1",
				timelineCursor: { epoch: "timeline-1", sequence: 1 },
				kinds: ["live_text"],
			});
			await settle();
		}

		expect(shown).toEqual(["I read", "I read the caller"]);
	});

	it("reconnects to a complete snapshot when a delta cursor resets", async () => {
		const initial = read();
		if (initial.type !== "page") throw new Error("expected page fixture");
		const fixture = client(initial);
		const timers: Array<() => void> = [];
		vi.mocked(fixture.transport.read).mockResolvedValueOnce({
			backend: { id: "backend", generation: "one" },
			routeAuthority: ROUTE_AUTHORITY,
			read: {
				type: "reset",
				binding: initial.page.binding,
				reason: "cursor_retired",
			},
		});
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
			setTimer: (callback) => {
				timers.push(callback);
				return timers.length;
			},
			clearTimer: vi.fn(),
		});
		controller.start();
		await settle();
		fixture.invalidation()?.({
			kind: "reset_required",
			interactionSessionId: "interaction-1",
		});
		await vi.waitFor(() => expect(fixture.close).toHaveBeenCalledTimes(1));
		expect(controller.getSnapshot()).toMatchObject({
			phase: "ready",
			reconnecting: true,
			error: "agent_chat_timeline_reset_required",
		});

		timers.shift()?.();
		await vi.waitFor(() =>
			expect(fixture.transport.subscribe).toHaveBeenCalledTimes(2),
		);
		expect(controller.getSnapshot()).toMatchObject({
			phase: "ready",
			reconnecting: false,
			error: undefined,
		});
	});

	it("reconnects through inspect without timer polling when the provider runtime exits", async () => {
		const fixture = client();
		const setTimer = vi.fn(() => 1);
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
			setTimer,
			clearTimer: vi.fn(),
		});
		const invalidated = vi.fn(() => true);
		controller.subscribeRuntimeInvalidation(invalidated);
		controller.start();
		await settle();
		invalidated.mockClear();

		fixture.invalidation()?.({
			kind: "changed",
			interactionSessionId: "interaction-1",
			timelineCursor: { epoch: "timeline-1", sequence: 1 },
			kinds: ["runtime"],
		});
		expect(invalidated).toHaveBeenCalledOnce();
		await vi.waitFor(() =>
			expect(fixture.transport.subscribe).toHaveBeenCalledTimes(2),
		);

		expect(fixture.close).toHaveBeenCalledTimes(1);
		expect(fixture.transport.read).not.toHaveBeenCalled();
		expect(fixture.transport.inspect).toHaveBeenCalledTimes(2);
		expect(controller.getSnapshot()).toMatchObject({
			phase: "ready",
			reconnecting: false,
			error: undefined,
		});
		expect(setTimer).not.toHaveBeenCalled();
	});

	it("fans runtime invalidation out to independent view subscriptions before reconnect", async () => {
		const fixture = client();
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
			setTimer: vi.fn(() => 1),
			clearTimer: vi.fn(),
		});
		const notified: string[] = [];
		const unsubscribeA = controller.subscribeRuntimeInvalidation(() => {
			notified.push("a");
			return true;
		});
		controller.subscribeRuntimeInvalidation(() => {
			throw new Error("detached view");
		});
		controller.subscribeRuntimeInvalidation(() => {
			notified.push("b");
			return true;
		});
		controller.start();
		await settle();
		notified.length = 0;

		const event = {
			kind: "changed" as const,
			interactionSessionId: "interaction-1",
			timelineCursor: { epoch: "timeline-1", sequence: 1 },
			kinds: ["runtime" as const],
		};
		fixture.invalidation()?.(event);
		expect(notified).toEqual(["a", "b"]);

		unsubscribeA();
		fixture.invalidation()?.(event);
		expect(notified).toEqual(["a", "b", "b"]);
	});

	it("notifies views when an accepted page replaces the runtime generation", async () => {
		const initial = read();
		if (initial.type !== "page") throw new Error("expected page fixture");
		const replacement = read();
		if (replacement.type !== "page") throw new Error("expected page fixture");
		replacement.page.binding.runtime = {
			runtimeGeneration: "runtime-2",
			providerEpoch: "query-2",
		};
		replacement.page.binding.bindingRevision = 2;
		const fixture = client(initial);
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		const invalidated = vi.fn(() => true);
		controller.subscribeRuntimeInvalidation(invalidated);
		controller.start();
		await settle();
		invalidated.mockClear();
		controller.retryConnection();
		await vi.waitFor(() =>
			expect(fixture.transport.subscribe).toHaveBeenCalledTimes(2),
		);
		expect(invalidated).not.toHaveBeenCalled();
		vi.mocked(fixture.transport.subscribe).mockResolvedValueOnce({
			subscriptionId: "subscription-2",
			backend: { id: "backend", generation: "one" },
			routeAuthority: ROUTE_AUTHORITY,
			initial: replacement,
			close: fixture.close,
		});

		controller.retryConnection();

		await vi.waitFor(() =>
			expect(
				controller.getSnapshot().page?.binding.runtime.runtimeGeneration,
			).toBe("runtime-2"),
		);
		expect(invalidated).toHaveBeenCalledOnce();
	});

	it("notifies views when the backend route changes at the same runtime generation", async () => {
		const fixture = client();
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		const invalidated = vi.fn((_generation: unknown) => true);
		controller.subscribeRuntimeInvalidation(invalidated);
		controller.start();
		await settle();
		invalidated.mockClear();

		const routeB = testDureBackendRouteAuthority("backend-b", "two");
		const replacement = read();
		if (replacement.type !== "page") throw new Error("expected page fixture");
		vi.mocked(fixture.transport.inspect).mockResolvedValue({
			backend: routeB.backend,
			routeAuthority: routeB,
			binding: replacement.page.binding,
		});
		vi.mocked(fixture.transport.subscribe).mockResolvedValue({
			subscriptionId: "subscription-2",
			backend: routeB.backend,
			routeAuthority: routeB,
			initial: replacement,
			close: fixture.close,
		});

		controller.retryConnection();
		await vi.waitFor(() => expect(invalidated).toHaveBeenCalledOnce());
		expect(invalidated.mock.calls[0]?.[0]).toMatchObject({
			routeAuthority: routeB,
			bindingRevision: 1,
			runtimeGeneration: "runtime-1",
			providerEpoch: "query-1",
		});
	});

	it("keeps runtime invalidation pending until a stable projection acknowledges it", async () => {
		const fixture = client();
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		const invalidated = vi
			.fn()
			.mockResolvedValueOnce(false)
			.mockResolvedValueOnce(true);
		controller.subscribeRuntimeInvalidation(invalidated);
		controller.start();
		await vi.waitFor(() => expect(invalidated).toHaveBeenCalledTimes(1));

		controller.retryConnection();
		await vi.waitFor(() => expect(invalidated).toHaveBeenCalledTimes(2));
		expect(invalidated.mock.calls[0]?.[0]).toEqual({
			routeAuthority: ROUTE_AUTHORITY,
			bindingRevision: 1,
			runtimeGeneration: "runtime-1",
			providerEpoch: "query-1",
		});

		controller.retryConnection();
		await vi.waitFor(() =>
			expect(fixture.transport.subscribe).toHaveBeenCalledTimes(3),
		);
		expect(invalidated).toHaveBeenCalledTimes(2);
	});

	it("never abandons reconnecting and converges after a long outage", async () => {
		// A runtime replacement (model/credential switch) can outlive any
		// fixed attempt budget — the pane must keep converging, bounded in
		// delay, unbounded in attempts.
		const fixture = client();
		const timers: Array<() => void> = [];
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
			setTimer: (callback) => {
				timers.push(callback);
				return timers.length;
			},
			clearTimer: vi.fn(),
		});
		const invalidated = vi.fn(() => true);
		controller.subscribeRuntimeInvalidation(invalidated);
		controller.start();
		await settle();
		invalidated.mockClear();
		vi.mocked(fixture.transport.inspect).mockRejectedValue(
			new Error("backend unavailable"),
		);
		fixture.invalidation()?.({
			kind: "error",
			error: new DureBackendRequestError(
				"conversation_subscription_closed",
				"subscription closed",
				{ kind: "transport" },
			),
		});
		expect(invalidated).toHaveBeenCalledOnce();
		await settle();

		// Well past the old give-up budget the pane must still be retrying.
		for (let attempt = 0; attempt < 9; attempt += 1) {
			const retry = timers.shift();
			expect(retry).toBeTypeOf("function");
			retry?.();
			await settle();
		}
		expect(controller.getSnapshot()).toMatchObject({
			phase: "ready",
			reconnecting: true,
		});

		// The moment the backend answers again, the pane converges.
		vi.mocked(fixture.transport.inspect).mockImplementation(async () => ({
			backend: { id: "backend", generation: "one" },
			routeAuthority: ROUTE_AUTHORITY,
			binding: (() => {
				const initial = read();
				if (initial.type !== "page") throw new Error("expected page");
				return initial.page.binding;
			})(),
		}));
		const retry = timers.shift();
		expect(retry).toBeTypeOf("function");
		retry?.();
		await settle();
		expect(controller.getSnapshot()).toMatchObject({
			phase: "ready",
			reconnecting: false,
		});
	});

	it("keeps the Window receiver while scheduling a reconnect after transport loss", async () => {
		const fixture = client();
		vi.mocked(fixture.transport.inspect).mockRejectedValueOnce(
			new Error("backend unavailable"),
		);
		const scheduled: Array<() => void> = [];
		const browserSetTimeout = vi.fn(function (
			this: typeof globalThis,
			callback: () => void,
		) {
			if (this !== globalThis) {
				throw new TypeError(
					"Can only call Window.setTimeout on instances of Window",
				);
			}
			scheduled.push(callback);
			return scheduled.length;
		});
		vi.stubGlobal("setTimeout", browserSetTimeout);

		try {
			const controller = new AgentChatSessionController({
				agentId: "agent-1",
				interactionSessionId: "interaction-1",
				client: fixture.transport,
			});
			controller.start();
			await settle();

			expect(controller.getSnapshot()).toMatchObject({
				phase: "error",
				reconnecting: true,
			});
			expect(scheduled).toHaveLength(1);

			scheduled.shift()?.();
			await settle();
			expect(controller.getSnapshot()).toMatchObject({
				phase: "ready",
				reconnecting: false,
			});
			controller.stop();
		} finally {
			vi.unstubAllGlobals();
		}
	});

	it("projects the server queue through bounded history without executing it locally", async () => {
		const openTurn = read();
		if (openTurn.type !== "page") throw new Error("expected page");
		openTurn.page.rows = [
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
		openTurn.page.activeTurn = {
			turnId: "turn-1",
			clientMessageId: "message-1",
		};
		openTurn.page.finalCursor = { epoch: "timeline-1", sequence: 1 };
		const fixture = client(openTurn);
		vi.mocked(fixture.transport.subscribe).mockImplementationOnce(
			async (_request, onInvalidation) => {
				fixtureInvalidation = onInvalidation;
				return {
					subscriptionId: "subscription-1",
					backend: { id: "backend", generation: "one" },
					routeAuthority: ROUTE_AUTHORITY,
					initial: openTurn,
					close: fixture.close,
				};
			},
		);
		let fixtureInvalidation:
			| ((
					event: Parameters<typeof fixture.transport.subscribe>[1] extends (
						event: infer E,
					) => void
						? E
						: never,
			  ) => void)
			| undefined;
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		await settle();
		expect(controller.getSnapshot().activeTurn).toBeTruthy();

		await controller.queueMessage("first");
		await controller.queueMessage("second");
		expect(
			controller.getSnapshot().queuedMessages.map((input) => input.preview),
		).toEqual(["first", "second"]);
		expect(fixture.transport.startTurn).not.toHaveBeenCalled();

		const removed = await controller.dequeueMessage(
			controller.getSnapshot().queuedMessages[1].clientMessageId,
		);
		expect(removed).toBe("second");
		await controller.queueMessage("second");

		const bounded = read();
		if (bounded.type !== "page") throw new Error("expected page");
		bounded.page.rows = Array.from({ length: 128 }, (_, index) =>
			messageRow(index + 6),
		);
		bounded.page.queuedInputs = fixture.queuePage();
		bounded.page.activeTurn = openTurn.page.activeTurn;
		bounded.page.finalCursor = { epoch: "timeline-1", sequence: 133 };
		vi.mocked(fixture.transport.read).mockResolvedValue({
			backend: { id: "backend", generation: "one" },
			routeAuthority: ROUTE_AUTHORITY,
			read: bounded,
		});
		fixtureInvalidation?.({
			kind: "changed",
			interactionSessionId: "interaction-1",
			timelineCursor: { epoch: "timeline-1", sequence: 133 },
			kinds: ["timeline"],
		});
		await settle();
		expect(controller.getSnapshot().page?.rows[0]?.cursor.sequence).toBe(6);
		expect(controller.getSnapshot().activeTurn).toEqual(
			openTurn.page.activeTurn,
		);
		expect(fixture.transport.startTurn).not.toHaveBeenCalled();

		// Refresh reads deltas after the known cursor; return only the new row.
		const finished = read();
		if (finished.type !== "page") throw new Error("expected page");
		finished.page.rows = [
			{
				cursor: { epoch: "timeline-1", sequence: 134 },
				item: {
					itemId: "turn-complete",
					turnId: "turn-1",
					clientMessageId: "message-1",
					providerMessageId: null,
					body: { type: "lifecycle", state: "turn_completed", detail: null },
					createdAtMs: 134,
				},
			},
		];
		finished.page.finalCursor = { epoch: "timeline-1", sequence: 134 };
		vi.mocked(fixture.transport.read).mockResolvedValue({
			backend: { id: "backend", generation: "one" },
			routeAuthority: ROUTE_AUTHORITY,
			read: finished,
		});
		fixtureInvalidation?.({
			kind: "changed",
			interactionSessionId: "interaction-1",
			timelineCursor: { epoch: "timeline-1", sequence: 134 },
			kinds: ["timeline"],
		});
		await settle();

		expect(fixture.transport.startTurn).not.toHaveBeenCalled();
		expect(
			vi
				.mocked(fixture.transport.enqueueTurn)
				.mock.calls.map(([request]) => request.input),
		).toEqual(["first", "second", "second"]);
		expect(controller.getSnapshot().queuedMessages).toEqual([]);
	});

	it("steers into the running turn and falls back to the queue when refused", async () => {
		const openTurn = read();
		if (openTurn.type !== "page") throw new Error("expected page");
		openTurn.page.rows = [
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
		openTurn.page.activeTurn = {
			turnId: "turn-1",
			clientMessageId: "message-1",
		};
		openTurn.page.finalCursor = { epoch: "timeline-1", sequence: 1 };
		const fixture = client(openTurn);
		vi.mocked(fixture.transport.subscribe).mockImplementationOnce(
			async (_request, _onInvalidation) => ({
				subscriptionId: "subscription-1",
				backend: { id: "backend", generation: "one" },
				routeAuthority: ROUTE_AUTHORITY,
				initial: openTurn,
				close: fixture.close,
			}),
		);
		// Reads after each send find the turn still running, with no new rows.
		vi.mocked(fixture.transport.read).mockImplementation(async (request) => ({
			backend: { id: "backend", generation: "one" },
			routeAuthority: ROUTE_AUTHORITY,
			read: fixture.project(
				{ ...openTurn, page: { ...openTurn.page, rows: [] } },
				request,
			),
		}));
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		await settle();
		expect(controller.getSnapshot().activeTurn).toBeTruthy();

		await controller.send("go left");
		expect(fixture.transport.steerTurn).toHaveBeenCalledTimes(1);
		expect(
			vi.mocked(fixture.transport.steerTurn).mock.calls[0]?.[0],
		).toMatchObject({ turnId: "turn-1", input: "go left" });
		expect(controller.getSnapshot().queuedMessages).toEqual([]);

		// A provider without a mid-turn channel is remembered: the refusal
		// queues the message, and later messages skip straight to the queue.
		vi.mocked(fixture.transport.steerTurn).mockRejectedValueOnce(
			new DureBackendRequestError(
				"agent_conversation_steer_unsupported",
				"Mid-turn input is not supported",
				{ kind: "operation", disposition: "terminal" },
			),
		);
		await controller.send("later");
		await controller.send("also later");
		expect(fixture.transport.steerTurn).toHaveBeenCalledTimes(2);
		expect(
			controller.getSnapshot().queuedMessages.map((input) => input.preview),
		).toEqual(["later", "also later"]);
	});

	it.each(["response-lost", "misleading-detail"])(
		"does not resend a delivered steer after %s",
		async (scenario) => {
			const openTurn = read();
			if (openTurn.type !== "page") throw new Error("expected page");
			openTurn.page.activeTurn = {
				turnId: "turn-1",
				clientMessageId: "message-1",
			};
			const fixture = client(openTurn);
			const delivered: string[] = [];
			const lostResponse = new DureBackendRequestError(
				scenario === "response-lost"
					? "backend_unreachable"
					: "agent_conversation_provider_failed",
				scenario === "response-lost"
					? "Response lost after delivery"
					: "steer_unsupported mentioned in an unrelated error",
				{ kind: "transport" },
			);
			vi.mocked(fixture.transport.steerTurn).mockImplementationOnce(
				async (request) => {
					delivered.push(request.input);
					throw lostResponse;
				},
			);
			const controller = new AgentChatSessionController({
				agentId: "agent-1",
				interactionSessionId: "interaction-1",
				client: fixture.transport,
			});
			controller.start();
			await settle();
			try {
				const outcome = await controller
					.send("apply once")
					.catch((error) => error);
				fixture.invalidation()?.({
					kind: "changed",
					interactionSessionId: "interaction-1",
					timelineCursor: { epoch: "timeline-1", sequence: 0 },
					kinds: ["timeline"],
				});
				await settle();
				expect(delivered).toEqual(["apply once"]);
				expect(fixture.transport.startTurn).not.toHaveBeenCalled();
				expect(controller.getSnapshot().queuedMessages).toEqual([]);
				expect(outcome).toBe(lostResponse);

				// Failure of one request does not disable steering for the session.
				openTurn.page.activeTurn = {
					turnId: "turn-2",
					clientMessageId: "message-2",
				};
				controller.retryConnection();
				await settle();
				await controller.send("new direction");
				expect(fixture.transport.steerTurn).toHaveBeenCalledTimes(2);
			} finally {
				controller.stop();
			}
		},
	);

	it.each(["prepared", "uncertain", "failed"] as const)(
		"retains the same send intent after a %s receipt",
		async (state) => {
			const fixture = client();
			vi.mocked(fixture.transport.startTurn).mockResolvedValueOnce(state);
			const controller = new AgentChatSessionController({
				agentId: "agent-1",
				interactionSessionId: "interaction-1",
				client: fixture.transport,
			});
			controller.start();
			await settle();
			try {
				await expect(
					controller.send("preserve this request"),
				).rejects.toBeInstanceOf(Error);
				expect(controller.getSnapshot().retryTurnAvailable).toBe(true);
				expect(fixture.transport.startTurn).toHaveBeenCalledTimes(1);
				if (state === "failed") {
					vi.mocked(fixture.transport.startTurn).mockResolvedValueOnce(
						"failed",
					);
					await expect(controller.retryTurn()).rejects.toBeInstanceOf(Error);
					// A draft that can't take it leaves it retained.
					await controller.editRetryableTurn(() => false);
					expect(controller.getSnapshot().retryTurnAvailable).toBe(true);
					const restore = vi.fn();
					await controller.editRetryableTurn(restore);
					expect(restore).toHaveBeenCalledWith(
						"preserve this request",
						expect.stringMatching(/^chat-message-/),
					);
				} else {
					await controller.retryTurn();
				}
				const attempts = vi.mocked(fixture.transport.startTurn).mock.calls;
				expect(attempts).toHaveLength(2);
				expect(attempts[1]).toEqual(attempts[0]);
				expect(controller.getSnapshot().retryTurnAvailable).toBe(false);
			} finally {
				controller.stop();
			}
		},
	);

	it("queues the composer's input without a steer attempt when no turn is running", async () => {
		const fixture = client();
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		await settle();
		expect(controller.getSnapshot().activeTurn).toBeFalsy();

		await controller.queueMessage("hello");
		await settle();
		expect(fixture.transport.steerTurn).not.toHaveBeenCalled();
		// The service owns execution even when the conversation is currently idle.
		expect(fixture.transport.startTurn).not.toHaveBeenCalled();
		expect(fixture.transport.enqueueTurn).toHaveBeenCalledTimes(1);
		expect(
			vi.mocked(fixture.transport.enqueueTurn).mock.calls[0]?.[0],
		).toMatchObject({ input: "hello" });
		expect(
			controller.getSnapshot().queuedMessages.map((input) => input.preview),
		).toEqual(["hello"]);
	});
});

/** Input written at a turn boundary: a refusal, a page with a running turn,
 * a started session and what each write carried. */
const refusal = (code: string) =>
	new DureBackendRequestError(code, code, {
		kind: "operation",
		disposition: "terminal",
	});
function running(): AgentTimelineReadV1 {
	const page = read();
	if (page.type !== "page") throw new Error("expected page");
	page.page.activeTurn = { turnId: "turn-1", clientMessageId: "message-1" };
	return page;
}
async function started(fixture: ReturnType<typeof client>) {
	const controller = new AgentChatSessionController({
		agentId: "agent-1",
		interactionSessionId: "interaction-1",
		client: fixture.transport,
	});
	controller.start();
	await settle();
	return controller;
}
const inputs = (write: (...args: never[]) => unknown) =>
	vi
		.mocked(write as DureAgentConversationClient["startTurn"])
		.mock.calls.map(([request]) => request.input);
const written = (write: (...args: never[]) => unknown, call = 0) =>
	vi.mocked(write as DureAgentConversationClient["startTurn"]).mock.calls[
		call
	]![0];

describe("whose message the backend is told an input is", () => {
	/** The input origin each write of `write` passed. */
	const origins = (write: (...args: never[]) => unknown) =>
		vi
			.mocked(write as DureAgentConversationClient["startTurn"])
			.mock.calls.map((call) => call[2]);

	it("marks every write of the composer's input as the person's", async () => {
		const idle = client();
		const composer = await started(idle);
		await composer.send("hello");
		await composer.queueMessage("later");
		const busy = client(running());
		await (await started(busy)).send("also");
		// Queued at a turn boundary, it is still the person's.
		const boundary = client();
		vi.mocked(boundary.transport.startTurn).mockRejectedValueOnce(
			refusal("agent_conversation_conflict"),
		);
		await (await started(boundary)).send("first");

		expect(origins(idle.transport.startTurn)).toEqual(["person"]);
		expect(origins(idle.transport.enqueueTurn)).toEqual(["person"]);
		expect(origins(busy.transport.steerTurn)).toEqual(["person"]);
		expect(origins(boundary.transport.startTurn)).toEqual(["person"]);
		expect(origins(boundary.transport.enqueueTurn)).toEqual(["person"]);
	});

	it("Retry keeps the retained input's origin", async () => {
		const fixture = client();
		vi.mocked(fixture.transport.startTurn).mockRejectedValueOnce(
			new Error("response lost"),
		);
		const controller = await started(fixture);
		await expect(controller.send("first")).rejects.toThrow("response lost");
		await controller.retryTurn();
		expect(origins(fixture.transport.startTurn)).toEqual(["person", "person"]);
		controller.stop();
	});

	it("never marks input from a sender outside the pane, such as dure send", async () => {
		const idle = client();
		await (await started(idle)).deliverFromSender("hello");
		const busy = client(running());
		await (await started(busy)).deliverFromSender("also");
		const boundary = client();
		vi.mocked(boundary.transport.startTurn).mockRejectedValueOnce(
			refusal("agent_conversation_conflict"),
		);
		await (await started(boundary)).deliverFromSender("first");

		expect(origins(idle.transport.startTurn)).toEqual([undefined]);
		expect(origins(busy.transport.steerTurn)).toEqual([undefined]);
		expect(origins(boundary.transport.startTurn)).toEqual([undefined]);
		expect(origins(boundary.transport.enqueueTurn)).toEqual([undefined]);
	});
});

describe("input whose sender keeps its own text", () => {
	it("starts a turn while none runs and steers the running one", async () => {
		const idle = client();
		expect(await (await started(idle)).deliverFromSender("hello")).toBe("sent");
		const busy = client(running());
		expect(await (await started(busy)).deliverFromSender("also")).toBe(
			"steered",
		);
		expect(written(busy.transport.steerTurn)).toMatchObject({
			turnId: "turn-1",
			input: "also",
		});
		for (const { transport } of [idle, busy]) {
			expect(transport.inspectInput).not.toHaveBeenCalled();
			expect(transport.enqueueTurn).not.toHaveBeenCalled();
		}
	});

	it.each([
		["a turn started under its new turn", "the same", read(), "startTurn"],
		["the running turn ended under its steer", "new", running(), "steerTurn"],
	] as const)(
		"is queued when %s, under %s IDs",
		async (_case, ids, page, write) => {
			const fixture = client(page);
			vi.mocked(fixture.transport[write]).mockRejectedValueOnce(
				refusal("agent_conversation_conflict"),
			);
			const controller = await started(fixture);

			expect(await controller.deliverFromSender("first")).toBe("queued");
			const refused = written(fixture.transport[write]);
			expect(fixture.transport.inspectInput).toHaveBeenCalledWith(
				expect.objectContaining({ clientMessageId: refused.clientMessageId }),
				ROUTE_AUTHORITY,
			);
			const queued = written(fixture.transport.enqueueTurn);
			expect(queued.input).toBe("first");
			// A refused steer may be recorded under its ID; a new turn is not.
			if (ids === "the same") expect(queued).toEqual(refused);
			else {
				expect(queued.clientMessageId).not.toBe(refused.clientMessageId);
				expect(queued.turnId).not.toBe(refused.turnId);
			}
			await vi.waitFor(() =>
				expect(
					controller.getSnapshot().queuedMessages.map((input) => input.preview),
				).toEqual(["first"]),
			);
			expect(controller.getSnapshot()).toMatchObject({
				sending: false,
				retryTurnAvailable: false,
			});
			expect(storedSubmissions.size).toBe(0);
		},
	);

	it("is queued when its provider refused the steer because its turn had ended", async () => {
		const fixture = client(running());
		vi.mocked(fixture.transport.steerTurn).mockRejectedValueOnce(
			refusal("agent_conversation_provider_failed"),
		);
		vi.mocked(fixture.transport.inspectInput).mockImplementationOnce(
			async () => ({
				kind: "turn",
				intent: written(fixture.transport.steerTurn),
				state: "failed",
			}),
		);
		const controller = await started(fixture);

		expect(await controller.deliverFromSender("first")).toBe("queued");
		expect(inputs(fixture.transport.enqueueTurn)).toEqual(["first"]);
	});

	it.each([
		["new turn", read(), "startTurn"],
		["steer", running(), "steerTurn"],
	] as const)(
		"is queued when the runtime is gone at its %s, and the session recovers it",
		async (_case, page, write) => {
			const fixture = client(page);
			vi.mocked(fixture.transport[write]).mockRejectedValueOnce(
				runtimeUnavailable(),
			);
			const controller = await started(fixture);
			expect(fixture.transport.recover).not.toHaveBeenCalled();

			expect(await controller.deliverFromSender("first")).toBe("queued");
			expect(fixture.transport.inspectInput).not.toHaveBeenCalled();
			expect(inputs(fixture.transport.enqueueTurn)).toEqual(["first"]);
			await settle();
			expect(fixture.transport.recover).toHaveBeenCalled();
		},
	);

	it.each([
		["accepted", "sent"],
		["prepared", "agent_conversation_turn_unconfirmed"],
		["uncertain", "agent_conversation_turn_unconfirmed"],
	] as const)(
		"reports a refused new turn the conversation kept as %s, without writing it again",
		async (state, outcome) => {
			const fixture = client();
			vi.mocked(fixture.transport.startTurn).mockRejectedValueOnce(
				refusal("agent_conversation_conflict"),
			);
			vi.mocked(fixture.transport.inspectInput).mockImplementationOnce(
				async () => ({
					kind: "turn",
					intent: written(fixture.transport.startTurn),
					state,
				}),
			);
			const controller = await started(fixture);

			const delivery = controller.deliverFromSender("first");
			if (outcome === "sent") expect(await delivery).toBe("sent");
			else await expect(delivery).rejects.toMatchObject({ code: outcome });
			expect(fixture.transport.startTurn).toHaveBeenCalledTimes(1);
			expect(fixture.transport.enqueueTurn).not.toHaveBeenCalled();
		},
	);

	it("is unconfirmed, not queued, when what the conversation kept cannot be read", async () => {
		const fixture = client(running());
		vi.mocked(fixture.transport.steerTurn).mockRejectedValueOnce(
			refusal("agent_conversation_conflict"),
		);
		vi.mocked(fixture.transport.inspectInput).mockRejectedValueOnce(
			new Error("read failed"),
		);
		const controller = await started(fixture);

		await expect(controller.deliverFromSender("first")).rejects.toMatchObject({
			code: "agent_conversation_turn_unconfirmed",
		});
		expect(fixture.transport.enqueueTurn).not.toHaveBeenCalled();
	});

	it("reports any other refusal once, keeps nothing, and lets the next send through", async () => {
		const fixture = client();
		vi.mocked(fixture.transport.startTurn).mockRejectedValueOnce(
			refusal("agent_conversation_store_failed"),
		);
		const controller = await started(fixture);

		await expect(controller.deliverFromSender("first")).rejects.toMatchObject({
			code: "agent_conversation_store_failed",
		});
		expect(fixture.transport.inspectInput).not.toHaveBeenCalled();
		expect(fixture.transport.enqueueTurn).not.toHaveBeenCalled();
		expect(controller.getSnapshot()).toMatchObject({
			sending: false,
			retryTurnAvailable: false,
		});
		expect(storedSubmissions.size).toBe(0);

		expect(await controller.deliverFromSender("second")).toBe("sent");
		expect(inputs(fixture.transport.startTurn)).toEqual(["first", "second"]);
	});

	it("reports the queue's refusal and leaves nothing behind", async () => {
		const fixture = client();
		vi.mocked(fixture.transport.startTurn).mockRejectedValueOnce(
			refusal("agent_conversation_conflict"),
		);
		vi.mocked(fixture.transport.enqueueTurn).mockRejectedValueOnce(
			refusal("agent_conversation_not_found"),
		);
		const controller = await started(fixture);

		await expect(controller.deliverFromSender("first")).rejects.toMatchObject({
			code: "agent_conversation_not_found",
		});
		expect(controller.getSnapshot().retryTurnAvailable).toBe(false);
		expect(storedSubmissions.size).toBe(0);
	});

	it("queues without steering again once the provider said it cannot take input mid-turn", async () => {
		const fixture = client(running());
		vi.mocked(fixture.transport.steerTurn).mockRejectedValueOnce(
			refusal("agent_conversation_steer_unsupported"),
		);
		const controller = await started(fixture);

		expect(await controller.deliverFromSender("first")).toBe("queued");
		expect(await controller.deliverFromSender("second")).toBe("queued");
		expect(fixture.transport.steerTurn).toHaveBeenCalledTimes(1);
		expect(fixture.transport.inspectInput).not.toHaveBeenCalled();
		expect(inputs(fixture.transport.enqueueTurn)).toEqual(["first", "second"]);
	});

	it("waits for the composer's send in flight, which goes first, and is queued behind its turn", async () => {
		const fixture = client();
		// The conversation admits one new turn; a second meets it running.
		let running = false;
		let admit = () => {};
		vi.mocked(fixture.transport.startTurn)
			.mockImplementationOnce(
				() =>
					new Promise((resolve) => {
						admit = () => {
							running = true;
							resolve("accepted");
						};
					}),
			)
			.mockImplementation(async () => {
				if (running) throw refusal("agent_conversation_conflict");
				return "accepted";
			});
		const controller = await started(fixture);
		const composer = controller.send("from the composer");
		await settle();
		const sender = controller.deliverFromSender("from dure send");
		await settle();
		expect(inputs(fixture.transport.startTurn)).toEqual(["from the composer"]);

		admit();
		await composer;
		expect(await sender).toBe("queued");
		expect(inputs(fixture.transport.startTurn)).toEqual([
			"from the composer",
			"from dure send",
		]);
		expect(inputs(fixture.transport.enqueueTurn)).toEqual(["from dure send"]);
		expect(controller.getSnapshot()).toMatchObject({
			sending: false,
			retryTurnAvailable: false,
		});
		expect(storedSubmissions.size).toBe(0);
	});

	it("holds the composer back while its own new turn is written", async () => {
		const fixture = client();
		let admit = () => {};
		vi.mocked(fixture.transport.startTurn).mockImplementationOnce(
			() => new Promise((resolve) => (admit = () => resolve("accepted"))),
		);
		const controller = await started(fixture);
		const sender = controller.deliverFromSender("from dure send");
		await settle();
		expect(controller.getSnapshot().sending).toBe(true);
		await expect(controller.send("from the composer")).rejects.toThrow(
			"agent_chat_turn_already_pending",
		);

		admit();
		expect(await sender).toBe("sent");
		expect(controller.getSnapshot().sending).toBe(false);
	});

	it("is not held back by a send the composer retains, which stays offered", async () => {
		const fixture = client();
		vi.mocked(fixture.transport.startTurn).mockRejectedValueOnce(
			new Error("response lost"),
		);
		const controller = await started(fixture);
		await expect(controller.send("from the composer")).rejects.toThrow(
			"response lost",
		);
		expect(controller.getSnapshot().retryTurnAvailable).toBe(true);

		expect(await controller.deliverFromSender("from dure send")).toBe("sent");
		expect(inputs(fixture.transport.startTurn)).toEqual([
			"from the composer",
			"from dure send",
		]);
		expect(controller.getSnapshot().retryTurnAvailable).toBe(true);
		expect(storedSubmissions.size).toBe(1);
		await expect(controller.send("composer again")).rejects.toThrow(
			"agent_chat_turn_already_pending",
		);
	});

	it("is not held back by a send retained before the app restarted", async () => {
		const retained: AgentChatSubmission = {
			agentId: "agent-1",
			kind: "start",
			routeAuthority: ROUTE_AUTHORITY,
			request: {
				schemaVersion: 1,
				interactionSessionId: "interaction-1",
				runtime: { runtimeGeneration: "runtime-1", providerEpoch: "query-1" },
				turnId: "chat-turn-earlier",
				clientMessageId: "chat-message-earlier",
				input: "refused before the restart",
				requestedAtMs: 1,
			},
		};
		storedSubmissions.set(agentChatSubmissionKey(retained), retained);
		const fixture = client();
		const controller = await started(fixture);
		expect(controller.getSnapshot().retryTurnAvailable).toBe(true);

		expect(await controller.deliverFromSender("reviewed")).toBe("sent");
		expect(inputs(fixture.transport.startTurn)).toEqual(["reviewed"]);
		expect(storedSubmissions.size).toBe(1);
	});
});

describe("the composer's input at a turn boundary", () => {
	it.each([
		["a turn started meanwhile", "agent_conversation_conflict"],
		["the runtime is gone", "agent_conversation_runtime_unavailable"],
	] as const)(
		"queues a new turn refused because %s as the same input, leaving nothing to retry",
		async (_case, code) => {
			const fixture = client();
			vi.mocked(fixture.transport.startTurn).mockRejectedValueOnce(
				refusal(code),
			);
			const controller = await started(fixture);
			const restore = vi.fn();

			await controller.send("first", restore);
			expect(written(fixture.transport.enqueueTurn)).toEqual(
				written(fixture.transport.startTurn),
			);
			expect(restore).not.toHaveBeenCalled();
			expect(controller.getSnapshot()).toMatchObject({
				sending: false,
				retryTurnAvailable: false,
				actionError: undefined,
			});
			await vi.waitFor(() =>
				expect(
					controller.getSnapshot().queuedMessages.map((input) => input.preview),
				).toEqual(["first"]),
			);
			expect(storedSubmissions.size).toBe(0);
		},
	);

	it("queues a steer refused because the turn ended as a new input", async () => {
		const fixture = client(running());
		vi.mocked(fixture.transport.steerTurn).mockRejectedValueOnce(
			refusal("agent_conversation_conflict"),
		);
		const controller = await started(fixture);

		await controller.send("first");
		const steer = written(fixture.transport.steerTurn);
		const queued = written(fixture.transport.enqueueTurn);
		expect(queued.input).toBe("first");
		expect(queued.clientMessageId).not.toBe(steer.clientMessageId);
		expect(fixture.transport.startTurn).not.toHaveBeenCalled();
		expect(controller.getSnapshot().retryTurnAvailable).toBe(false);
		expect(storedSubmissions.size).toBe(0);
	});

	it("keeps a new turn whose queued copy it cannot confirm, and Retry finds it queued", async () => {
		const fixture = client();
		vi.mocked(fixture.transport.startTurn).mockRejectedValueOnce(
			refusal("agent_conversation_conflict"),
		);
		const enqueue = vi
			.mocked(fixture.transport.enqueueTurn)
			.getMockImplementation()!;
		vi.mocked(fixture.transport.enqueueTurn).mockImplementationOnce(
			async (intent, route) => {
				await enqueue(intent, route);
				throw new Error("response lost");
			},
		);
		const controller = await started(fixture);
		const restore = vi.fn();

		await expect(controller.send("first", restore)).rejects.toThrow(
			"response lost",
		);
		expect(restore).not.toHaveBeenCalled();
		expect(controller.getSnapshot()).toMatchObject({
			retryTurnAvailable: true,
			actionError: "response lost",
		});
		// The record stays the new turn it was written as.
		expect([...storedSubmissions.values()]).toMatchObject([
			{ kind: "start", request: written(fixture.transport.startTurn) },
		]);

		await controller.retryTurn();
		expect(fixture.transport.startTurn).toHaveBeenCalledTimes(1);
		expect(fixture.transport.enqueueTurn).toHaveBeenCalledTimes(1);
		expect(controller.getSnapshot()).toMatchObject({
			retryTurnAvailable: false,
			actionError: undefined,
		});
		expect(storedSubmissions.size).toBe(0);
	});

	it("queues a kept send on Retry when a turn has started since", async () => {
		const fixture = client();
		vi.mocked(fixture.transport.startTurn)
			.mockRejectedValueOnce(new Error("response lost"))
			.mockRejectedValueOnce(refusal("agent_conversation_conflict"));
		const controller = await started(fixture);
		await expect(controller.send("first")).rejects.toThrow("response lost");
		expect(controller.getSnapshot().retryTurnAvailable).toBe(true);

		await controller.retryTurn();
		expect(written(fixture.transport.startTurn, 1)).toEqual(
			written(fixture.transport.startTurn),
		);
		expect(written(fixture.transport.enqueueTurn)).toEqual(
			written(fixture.transport.startTurn),
		);
		expect(controller.getSnapshot()).toMatchObject({
			sending: false,
			retryTurnAvailable: false,
			actionError: undefined,
		});
		expect(storedSubmissions.size).toBe(0);
	});

	it("gives input it neither delivered nor kept back through restore", async () => {
		const fixture = client(running());
		const stored = refusal("agent_conversation_store_failed");
		vi.mocked(fixture.transport.steerTurn).mockRejectedValueOnce(stored);
		const controller = await started(fixture);
		const restore = vi.fn();

		await expect(controller.send("first", restore)).rejects.toBe(stored);
		expect(restore).toHaveBeenCalledWith("first", stored);
		expect(fixture.transport.enqueueTurn).not.toHaveBeenCalled();
		expect(controller.getSnapshot()).toMatchObject({
			sending: false,
			retryTurnAvailable: false,
			actionError: undefined,
		});
		expect(storedSubmissions.size).toBe(0);

		// Refused before it is written, while another send is in flight.
		let admit = () => {};
		vi.mocked(fixture.transport.steerTurn).mockImplementationOnce(
			() => new Promise((resolve) => (admit = () => resolve())),
		);
		const sender = controller.deliverFromSender("from dure send");
		await settle();
		await expect(controller.send("second", restore)).rejects.toThrow(
			"agent_chat_turn_already_pending",
		);
		expect(restore).toHaveBeenLastCalledWith(
			"second",
			expect.objectContaining({ message: "agent_chat_turn_already_pending" }),
		);
		admit();
		expect(await sender).toBe("steered");
	});
	it("releases sending before the conversation's refresh, which may run on", async () => {
		const fixture = client(running());
		const controller = await started(fixture);
		// Reads after the steer do not answer yet, as while a turn streams.
		vi.mocked(fixture.transport.read).mockImplementation(
			() => new Promise(() => {}),
		);

		await controller.send("first");
		await vi.waitFor(() => expect(fixture.transport.read).toHaveBeenCalled());
		expect(controller.getSnapshot().sending).toBe(false);
	});

	it("gives a steer's text back even while another window's send is retained", async () => {
		const fixture = client(running());
		const controller = await started(fixture);
		const other: AgentChatSubmission = {
			agentId: "agent-1",
			kind: "start",
			routeAuthority: ROUTE_AUTHORITY,
			request: {
				schemaVersion: 1,
				interactionSessionId: "interaction-1",
				runtime: { runtimeGeneration: "runtime-1", providerEpoch: "query-1" },
				turnId: "chat-turn-other",
				clientMessageId: "chat-message-other",
				input: "from the other window",
				requestedAtMs: 5,
			},
		};
		const lost = new DureBackendRequestError("backend_unreachable", "lost", {
			kind: "transport",
		});
		vi.mocked(fixture.transport.steerTurn).mockImplementationOnce(async () => {
			// The other window retains its send meanwhile.
			storedSubmissions.set(agentChatSubmissionKey(other), other);
			fixture.invalidation()?.({
				kind: "changed",
				interactionSessionId: "interaction-1",
				timelineCursor: { epoch: "timeline-1", sequence: 0 },
				kinds: ["timeline"],
			});
			await vi.waitFor(() =>
				expect(controller.getSnapshot().retryTurnAvailable).toBe(true),
			);
			throw lost;
		});
		const restore = vi.fn();

		await expect(controller.send("mine", restore)).rejects.toBe(lost);
		expect(restore).toHaveBeenCalledWith("mine", lost);
		expect(controller.getSnapshot().actionError).toBeUndefined();
		expect([...storedSubmissions.values()]).toEqual([other]);
	});
});

describe("goal observation and writes", () => {
	it("reobserves a teammate's goal through the conversation and does not replay a conflicting edit", async () => {
		const fixture = client();
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
			id: () => "goal-edit-1",
		});
		controller.start();
		await settle();
		const next = read();
		if (next.type !== "page") throw new Error("expected page");
		const goal = {
			schemaVersion: 1 as const,
			agentId: "agent-1",
			objective: "Teammate direction",
			status: "paused" as const,
			revision: 2,
			detail: null,
			activationCursor: { epoch: "timeline-1", sequence: 0 },
			createdAtMs: 1,
			updatedAtMs: 2,
		};
		next.page.goal = goal;
		vi.mocked(fixture.transport.read).mockResolvedValue({
			backend: { id: "backend", generation: "one" },
			routeAuthority: ROUTE_AUTHORITY,
			read: next,
		});
		fixture.invalidation()?.({
			kind: "changed",
			interactionSessionId: "interaction-1",
			timelineCursor: { epoch: "timeline-1", sequence: 0 },
			kinds: ["goal"],
		});
		await settle();
		expect(controller.getSnapshot().page?.goal).toEqual(goal);
		const put = vi.fn().mockRejectedValue(
			new DureBackendRequestError("agent_goal_conflict", "conflict", {
				kind: "operation",
				disposition: "terminal",
			}),
		);
		fixture.transport.putGoal = put;
		expect(
			await controller.putGoal({
				objective: "My direction",
				expectedRevision: 1,
				status: "active",
			}),
		).toBe(false);
		expect(put).toHaveBeenCalledExactlyOnceWith(
			{
				schemaVersion: 1,
				agentId: "agent-1",
				expectedRevision: 1,
				objective: "My direction",
				status: "active",
				idempotencyKey: "goal-edit-1",
				detail: null,
			},
			ROUTE_AUTHORITY,
		);
		expect(controller.getSnapshot().goalError).toBeTruthy();
		expect(controller.getSnapshot().page?.goal).toEqual(goal);
		expect(controller.getSnapshot().savingGoal).toBe(false);
		controller.stop();
	});
	it("projects the server snapshot after saving rather than replacing it with a mutation receipt", async () => {
		const fixture = client();
		const controller = new AgentChatSessionController({
			agentId: "agent-1",
			interactionSessionId: "interaction-1",
			client: fixture.transport,
		});
		controller.start();
		await settle();
		const next = read();
		if (next.type !== "page") throw new Error("expected page");
		const receipt = {
			schemaVersion: 1 as const,
			agentId: "agent-1",
			objective: "First direction",
			status: "active" as const,
			revision: 1,
			detail: null,
			activationCursor: { epoch: "timeline-1", sequence: 0 },
			createdAtMs: 1,
			updatedAtMs: 2,
		};
		next.page.goal = {
			...receipt,
			objective: "Newer teammate direction",
			revision: 2,
		};
		fixture.transport.putGoal = vi.fn().mockResolvedValue(receipt);
		vi.mocked(fixture.transport.read).mockResolvedValue({
			backend: { id: "backend", generation: "one" },
			routeAuthority: ROUTE_AUTHORITY,
			read: next,
		});
		expect(
			await controller.putGoal({
				objective: receipt.objective,
				status: "active",
				expectedRevision: 0,
			}),
		).toBe(true);
		expect(controller.getSnapshot().page?.goal).toEqual(next.page.goal);
		controller.stop();
	});
});

describe("input whose backend decides where it goes (deliver_input)", () => {
	/** The input each `deliver_input` request carried, without the runtime. */
	const asked = (fixture: ReturnType<typeof client>) =>
		vi
			.mocked(fixture.transport.deliverInput)
			.mock.calls.map(([{ turnId, clientMessageId, input }, , origin]) => ({
				turnId,
				clientMessageId,
				input,
				origin,
			}));
	const untouched = (fixture: ReturnType<typeof client>) => {
		const { startTurn, steerTurn, enqueueTurn, answerPending } =
			fixture.transport;
		for (const write of [startTurn, steerTurn, enqueueTurn, answerPending])
			expect(write).not.toHaveBeenCalled();
	};

	it("asks the backend once for each input and reports where it went", async () => {
		for (const [page, answer, reported] of [
			[read(), "started", "sent"],
			[running(), "steered", "steered"],
			[running(), "queued", "queued"],
			[read(), "relaunching", "queued"],
		] as const) {
			const fixture = client(page);
			vi.mocked(fixture.transport.deliverInput).mockResolvedValue(answer);
			const controller = await started(fixture);
			expect(await controller.deliverFromSender("hello")).toBe(reported);
			await controller.send("from the person");
			expect(asked(fixture)).toMatchObject([
				{ input: "hello", origin: undefined },
				{ input: "from the person", origin: "person" },
			]);
			// Each is a new input with IDs of its own, even while a turn runs.
			const [first, second] = asked(fixture);
			expect(second!.clientMessageId).not.toBe(first!.clientMessageId);
			expect(first!.turnId).not.toBe("turn-1");
			untouched(fixture);
			expect(controller.getSnapshot().retryTurnAvailable).toBe(false);
			controller.stop();
		}
	});

	/** A conversation whose provider exited. */
	const ended = () => {
		const value = read();
		if (value.type !== "page") throw new Error("expected page fixture");
		value.page.rows = [
			lifecycleRow(1, "session_ready", null),
			lifecycleRow(2, "session_exited", '{"code":143,"signal":null}'),
		];
		value.page.finalCursor.sequence = 2;
		return value;
	};

	it("asks the backend about input for a conversation whose provider exited, as about any other", async () => {
		const fixture = client(ended());
		vi.mocked(fixture.transport.deliverInput).mockResolvedValue("relaunching");
		const controller = await started(fixture);
		expect(observedProviderExit(controller.getSnapshot().page)).toEqual({
			itemId: "lifecycle-2",
			reason: "exit 143",
		});
		const restore = vi.fn();
		await controller.send("hello", restore);
		expect(controller.getSnapshot().startingForInput).toBe(true);
		expect(await controller.deliverFromSender("from an agent")).toBe("queued");
		expect(asked(fixture)).toMatchObject([
			{ input: "hello", origin: "person" },
			{ input: "from an agent", origin: undefined },
		]);
		expect(restore).not.toHaveBeenCalled();
		expect(storedSubmissions.size).toBe(0);
		untouched(fixture);
		controller.stop();
	});

	const refused = () =>
		new DureBackendRequestError(
			"agent_conversation_runtime_unavailable",
			"agent_conversation_runtime_unavailable",
			{ kind: "operation", disposition: "terminal" },
		);

	it("keeps refused input whose draft cannot take it, for the next composer to return", async () => {
		const fixture = client(ended());
		vi.mocked(fixture.transport.deliverInput).mockRejectedValueOnce(refused());
		vi.mocked(fixture.transport.inspectInput).mockResolvedValue(null);
		const controller = await started(fixture);
		await expect(controller.send("hello", () => false)).rejects.toThrow(
			"agent_conversation_runtime_unavailable",
		);
		expect(storedSubmissions.size).toBe(1);
		expect(controller.getSnapshot().retryTurnAvailable).toBe(true);
		await vi.waitFor(() =>
			expect(controller.getSnapshot()).toMatchObject({
				phase: "ready",
				reconnecting: false,
			}),
		);

		const restore = vi.fn();
		await controller.editRetryableTurn(restore, "lifecycle-2");
		expect(restore).toHaveBeenCalledExactlyOnceWith("hello", expect.anything());
		expect(storedSubmissions.size).toBe(0);
		controller.stop();
	});

	it("does not return refused input again whose record could not be retired", async () => {
		const fixture = client(ended());
		vi.mocked(fixture.transport.deliverInput).mockRejectedValueOnce(refused());
		const controller = await started(fixture);
		const removal = vi
			.spyOn(agentChatSubmissionStore, "remove")
			.mockRejectedValueOnce(new Error("The record could not be removed"));
		const restore = vi.fn();
		await expect(controller.send("hello", restore)).rejects.toThrow();
		expect(removal).toHaveBeenCalledOnce();
		expect(controller.getSnapshot().retryTurnAvailable).toBe(true);
		await controller.editRetryableTurn(restore, "lifecycle-2");
		expect(restore).toHaveBeenCalledOnce();
		removal.mockRestore();
		controller.stop();
	});

	it("says for which runtime input was refused until the next send, also after it reconnects", async () => {
		const fixture = client(ended());
		const deliver = vi.mocked(fixture.transport.deliverInput);
		deliver.mockRejectedValueOnce(refused());
		const controller = await started(fixture);
		const { runtime } = controller.getSnapshot().page!.binding;
		await expect(controller.send("hello", vi.fn())).rejects.toThrow();
		await vi.waitFor(() =>
			expect(controller.getSnapshot()).toMatchObject({
				phase: "ready",
				reconnecting: false,
				inputRefusedFor: runtime,
			}),
		);
		deliver.mockResolvedValueOnce("relaunching");
		await controller.send("hello", vi.fn());
		expect(controller.getSnapshot().inputRefusedFor).toBeUndefined();
		// Stopped while it started: the next refusal ends that start.
		expect(controller.getSnapshot().startingForInput).toBe(true);
		deliver.mockRejectedValueOnce(refused());
		await expect(controller.send("again", vi.fn())).rejects.toThrow();
		expect(controller.getSnapshot().startingForInput).toBe(false);
		controller.stop();
	});

	it("stops saying that a start runs when nothing is heard of it for a while", async () => {
		const fixture = client(ended());
		vi.mocked(fixture.transport.deliverInput).mockResolvedValue("relaunching");
		const controller = await started(fixture);
		vi.useFakeTimers();
		try {
			await controller.send("hello", vi.fn());
			await vi.advanceTimersByTimeAsync(START_NOTE_MS - 1);
			expect(controller.getSnapshot().startingForInput).toBe(true);
			await vi.advanceTimersByTimeAsync(1);
			expect(controller.getSnapshot().startingForInput).toBe(false);
		} finally {
			vi.useRealTimers();
			controller.stop();
		}
	});

	it("gives the text back when the backend refuses it with nothing sent, and keeps a refused Retry", async () => {
		const fixture = client(ended());
		const deliver = vi.mocked(fixture.transport.deliverInput);
		deliver.mockRejectedValueOnce(refused());
		const controller = await started(fixture);
		const restore = vi.fn();
		await expect(controller.send("hello", restore)).rejects.toThrow(
			"agent_conversation_runtime_unavailable",
		);
		expect(restore).toHaveBeenCalledExactlyOnceWith("hello", expect.anything());
		expect(storedSubmissions.size).toBe(0);
		expect(controller.getSnapshot().retryTurnAvailable).toBe(false);
		await vi.waitFor(() =>
			expect(controller.getSnapshot()).toMatchObject({
				phase: "ready",
				reconnecting: false,
			}),
		);

		// Retry has nowhere to give its text back to.
		deliver.mockRejectedValueOnce(new Error("response lost"));
		await expect(controller.send("again", restore)).rejects.toThrow();
		deliver.mockRejectedValueOnce(refused());
		await expect(controller.retryTurn()).rejects.toThrow();
		expect(storedSubmissions.size).toBe(1);
		expect(controller.getSnapshot().retryTurnAvailable).toBe(true);
		controller.stop();
	});

	it("returns a send left unconfirmed to the draft for an exit only when the conversation did not take it", async () => {
		for (const taken of [true, false]) {
			const fixture = client(ended());
			const deliver = vi.mocked(fixture.transport.deliverInput);
			deliver.mockRejectedValueOnce(new Error("response lost"));
			const controller = await started(fixture);
			await expect(controller.send("hello")).rejects.toThrow("response lost");
			const [request] = deliver.mock.calls[0]!;
			vi.mocked(fixture.transport.inspectInput).mockResolvedValue(
				taken
					? {
							kind: "queued",
							intent: request,
							state: "queued",
						}
					: null,
			);
			const restore = vi.fn(() => true);
			await controller.editRetryableTurn(restore, "lifecycle-2");
			expect(restore).toHaveBeenCalledTimes(taken ? 0 : 1);
			expect(storedSubmissions.size).toBe(0);
			expect(controller.getSnapshot()).toMatchObject({
				retryTurnAvailable: false,
				actionError: undefined,
			});
			controller.stop();
		}
	});

	it("does not return a send the conversation keeps for a later runtime, or under its second ID after a refused steer", async () => {
		for (const requeued of [false, true]) {
			const fixture = client(ended());
			const deliver = vi.mocked(fixture.transport.deliverInput);
			deliver.mockRejectedValueOnce(new Error("response lost"));
			const controller = await started(fixture);
			await expect(controller.send("hello")).rejects.toThrow("response lost");
			const [request] = deliver.mock.calls[0]!;
			const intent = {
				...request,
				runtime: { ...request.runtime, providerEpoch: "later" },
			};
			const queuedId = `${request.clientMessageId}-queued`;
			vi.mocked(fixture.transport.inspectInput).mockImplementation(
				async ({ clientMessageId }) => {
					if (!requeued) return { kind: "queued", intent, state: "queued" };
					if (clientMessageId === queuedId)
						return {
							kind: "queued",
							intent: { ...intent, clientMessageId, turnId: queuedId },
							state: "queued",
						};
					return {
						kind: "turn",
						intent: { ...intent, turnId: "running-turn" },
						state: "failed",
					};
				},
			);
			const restore = vi.fn();
			await controller.editRetryableTurn(restore, "lifecycle-2");
			expect(restore).not.toHaveBeenCalled();
			expect(storedSubmissions.size).toBe(0);
			controller.stop();
		}
	});

	/** A conversation whose latest turn failed, with the message it kept. */
	const failedTurn = (userInput = "finish the report") => {
		const value = read();
		if (value.type !== "page") throw new Error("expected page fixture");
		value.page.latestFailure = {
			itemId: "failure-1",
			createdAtMs: 2,
			reason: "provider_error",
			userInput,
		};
		return value;
	};

	it("sends a failed turn's message again once, as the person's, for every surface of the session", async () => {
		const fixture = client(failedTurn());
		vi.mocked(fixture.transport.deliverInput).mockResolvedValue("started");
		const controller = await started(fixture);
		// Two surfaces press it at once; reads still name the same failure.
		await Promise.all([
			controller.resendFailedTurn(),
			controller.resendFailedTurn(),
		]);
		await vi.waitFor(() => expect(fixture.transport.read).toHaveBeenCalled());
		await settle();
		await controller.resendFailedTurn();
		expect(asked(fixture)).toMatchObject([
			{ input: "finish the report", origin: "person" },
		]);
		controller.stop();
	});

	it("does not send a failed turn's message again once its answer had begun", async () => {
		const value = failedTurn();
		if (value.type !== "page") throw new Error("expected page fixture");
		value.page.liveText = [
			{
				streamId: "stream-1",
				itemId: "stream-1",
				kind: "assistant",
				text: "Reading",
				turnId: null,
				clientMessageId: "message-1",
				providerMessageId: "answer-1",
				updatedAtMs: 3,
			},
		];
		const fixture = client(value);
		const controller = await started(fixture);
		await controller.resendFailedTurn();
		expect(asked(fixture)).toEqual([]);
		controller.stop();
	});

	it("keeps a failed turn's resend it could not confirm for Retry, not for a second send", async () => {
		const fixture = client(failedTurn());
		const deliver = vi.mocked(fixture.transport.deliverInput);
		deliver.mockResolvedValueOnce("unconfirmed").mockResolvedValue("started");
		const controller = await started(fixture);
		await expect(controller.resendFailedTurn()).rejects.toThrow();
		expect(controller.getSnapshot()).toMatchObject({
			retryTurnAvailable: true,
			resentFailureItemId: "failure-1",
		});
		await controller.retryTurn();
		const [first, again] = asked(fixture);
		expect(again).toEqual(first);
		await controller.resendFailedTurn();
		expect(deliver).toHaveBeenCalledTimes(2);
		controller.stop();
	});

	it("says why a failed turn's resend did not go, and offers it again", async () => {
		// Over the input limit: refused before anything is sent or kept.
		const fixture = client(failedTurn("x".repeat(256 * 1024 + 1)));
		const controller = await started(fixture);
		await expect(controller.resendFailedTurn()).rejects.toThrow();
		expect(asked(fixture)).toEqual([]);
		const { actionError, resentFailureItemId, sending } =
			controller.getSnapshot();
		expect(actionError).toBeTruthy();
		expect(resentFailureItemId).toBeUndefined();
		expect(sending).toBe(false);
		controller.stop();
	});

	/** A conversation whose newest message Dure could not confirm. */
	const unconfirmedMessage = () => {
		const value = read();
		if (value.type !== "page") throw new Error("expected page fixture");
		const row = (
			sequence: number,
			body: AgentTimelineRowV1["item"]["body"],
		): AgentTimelineRowV1 => ({
			cursor: { epoch: "timeline-1", sequence },
			item: {
				itemId: `item-${sequence}`,
				turnId: "turn-1",
				clientMessageId: "message-1",
				providerMessageId: null,
				body,
				createdAtMs: sequence,
			},
		});
		value.page.rows = [
			row(1, { type: "message", role: "user", markdown: "and run clippy" }),
			row(2, {
				type: "error",
				code: "agent_conversation_turn_unconfirmed",
				message: "Message delivery could not be confirmed.",
			}),
		];
		value.page.finalCursor = { epoch: "timeline-1", sequence: 2 };
		return value;
	};

	it("sends a message whose delivery could not be confirmed again once, as a new message of the person's", async () => {
		const fixture = client(unconfirmedMessage());
		vi.mocked(fixture.transport.deliverInput).mockResolvedValue("started");
		const controller = await started(fixture);
		// Two surfaces press it at once; reads still show the same message.
		await Promise.all([
			controller.sendUnconfirmedAgain("message-1"),
			controller.sendUnconfirmedAgain("message-1"),
		]);
		await vi.waitFor(() => expect(fixture.transport.read).toHaveBeenCalled());
		await settle();
		await controller.sendUnconfirmedAgain("message-1");
		const sent = asked(fixture);
		expect(sent).toMatchObject([{ input: "and run clippy", origin: "person" }]);
		const phone = resendIds("message-1");
		expect(sent[0]).toMatchObject({ clientMessageId: phone.clientMessageId, turnId: phone.turnId });
		expect(sent[0]?.clientMessageId).not.toBe("message-1");
		controller.stop();
	});

	it("says why that message did not go again, and offers it again", async () => {
		const value = unconfirmedMessage();
		if (value.type !== "page") throw new Error("expected page fixture");
		// Over the input limit: refused before anything is sent or kept.
		const body = value.page.rows[0]!.item.body;
		if (body.type !== "message") throw new Error("expected a message");
		body.markdown = "x".repeat(256 * 1024 + 1);
		const fixture = client(value);
		const controller = await started(fixture);
		await expect(controller.sendUnconfirmedAgain("message-1")).rejects.toThrow();
		expect(asked(fixture)).toEqual([]);
		const { actionError, sending } = controller.getSnapshot();
		expect(actionError).toBeTruthy();
		expect(sending).toBe(false);
		expect(unconfirmedToSendAgain(controller.getSnapshot()).available.has("message-1")).toBe(true);
		controller.stop();
	});

	it("reports a missing delivery operation before an older backend can pick unrelated steer IDs", async () => {
		const value = unconfirmedMessage();
		if (value.type !== "page") throw new Error("expected page");
		value.page.activeTurn = { turnId: "turn-2", clientMessageId: "another" };
		const fixture = client(value);
		const controller = await started(fixture);
		await expect(controller.sendUnconfirmedAgain("message-1")).rejects.toThrow();
		untouched(fixture);
		expect(controller.getSnapshot().retryTurnAvailable).toBe(false);
		expect(controller.getSnapshot().actionError).toBeTruthy();
		controller.stop();
	});

	it("uses a fresh identity only after a recorded provider refusal", async () => {
		const fixture = client(unconfirmedMessage());
		vi.mocked(fixture.transport.deliverInput)
			.mockRejectedValueOnce(terminalProviderFailure())
			.mockResolvedValue("started");
		const controller = await started(fixture);
		await expect(controller.sendUnconfirmedAgain("message-1")).rejects.toThrow("provider failed");
		expect(controller.getSnapshot().retryTurnAvailable).toBe(false);
		await controller.sendUnconfirmedAgain("message-1");
		const [first, second] = asked(fixture);
		expect(second?.input).toBe("and run clippy");
		expect(second?.clientMessageId).not.toBe(first?.clientMessageId);
		controller.stop();
	});

	it("retains the same resend for Retry when the answer never arrives", async () => {
		const fixture = client(unconfirmedMessage());
		vi.mocked(fixture.transport.deliverInput)
			.mockRejectedValueOnce(new DureBackendRequestError("backend_unreachable", "lost", { kind: "transport" }))
			.mockResolvedValue("steered");
		const controller = await started(fixture);
		await expect(controller.sendUnconfirmedAgain("message-1")).rejects.toThrow("lost");
		await settle();
		expect(controller.getSnapshot().retryTurnAvailable).toBe(true);
		await controller.sendUnconfirmedAgain("message-1");
		expect(asked(fixture)).toHaveLength(1);
		await controller.retryTurn();
		const [first, second] = asked(fixture);
		expect(second).toEqual(first);
		controller.stop();
	});

	it("asks again under the same IDs on Retry when it could not confirm the input", async () => {
		for (const unknown of [
			new Error("response lost"),
			"unconfirmed" as const,
		]) {
			const fixture = client(running());
			const deliver = vi.mocked(fixture.transport.deliverInput);
			if (unknown instanceof Error) deliver.mockRejectedValueOnce(unknown);
			else deliver.mockResolvedValueOnce(unknown);
			deliver.mockResolvedValueOnce("steered");
			const controller = await started(fixture);
			await expect(controller.send("hello")).rejects.toThrow();
			expect(controller.getSnapshot().retryTurnAvailable).toBe(true);
			expect(storedSubmissions.size).toBe(1);

			await controller.retryTurn();
			const [first, again] = asked(fixture);
			expect(again).toEqual(first);
			expect(controller.getSnapshot().retryTurnAvailable).toBe(false);
			expect(storedSubmissions.size).toBe(0);
			untouched(fixture);
			controller.stop();
		}
	});

	/** A send the backend answers as unconfirmed under its IDs every time,
	 * and what the conversation keeps of it: each read gives the next of
	 * `states`, the last one from then on. Any other input is taken. */
	async function unconfirmedSend(
		states: readonly ("prepared" | "failed" | "uncertain")[],
		{ cloud = false, editOf }: { cloud?: boolean; editOf?: string } = {},
	) {
		const page = running();
		if (page.type === "page" && cloud) page.page.place = { kind: "cloud" };
		const fixture = client(page);
		const deliver = vi.mocked(fixture.transport.deliverInput);
		let firstId: string | undefined;
		deliver.mockImplementation(async ({ clientMessageId }) => {
			firstId ??= clientMessageId;
			return clientMessageId === firstId ? "unconfirmed" : "steered";
		});
		const controller = await started(fixture);
		await expect(
			controller.send("hello", undefined, editOf),
		).rejects.toThrow();
		const [request] = deliver.mock.calls[0]!;
		let reads = 0;
		vi.mocked(fixture.transport.inspectInput).mockImplementation(
			async ({ clientMessageId }) =>
				clientMessageId === request.clientMessageId
					? {
							kind: "turn",
							intent: { ...request, turnId: "turn-1" },
							state: states[Math.min(reads++, states.length - 1)]!,
						}
					: null,
		);
		return { fixture, controller, first: asked(fixture)[0]! };
	}

	it.each([
		["failed", "a chat message"],
		["uncertain", "an edited Work message"],
	] as const)(
		"sends a turn that ended without a confirmation (%s) as a new message on Retry: %s",
		async (state, message) => {
			const editOf =
				message === "an edited Work message" ? "team-mention-abc" : undefined;
			const { fixture, controller, first } = await unconfirmedSend([state], {
				editOf,
			});
			// One press delivers the text once, and Send opens again.
			await controller.retryTurn();
			const [, again, fresh, ...more] = asked(fixture);
			expect(again).toEqual(first);
			expect(fresh).toMatchObject({ input: "hello", origin: "person" });
			expect(fresh?.clientMessageId).not.toBe(first.clientMessageId);
			expect(fresh?.turnId).not.toBe(first.turnId);
			// An edited Work message stays one: its answer still goes to Work.
			if (editOf)
				for (const sent of [first, fresh])
					expect(sent?.clientMessageId).toMatch(/^team-mention-abc-edited-/);
			expect(more).toEqual([]);
			expect(controller.getSnapshot()).toMatchObject({
				sending: false,
				retryTurnAvailable: false,
				actionError: undefined,
			});
			expect(storedSubmissions.size).toBe(0);
			untouched(fixture);
			controller.stop();
		},
	);

	it.each([
		// Its provider may still confirm it.
		["a turn its provider is still taking", ["prepared"], false],
		// It was read before the backend was asked: one that ends meanwhile
		// may have been refused and queued again by the request that sent it.
		["a turn that ended while Retry ran", ["prepared", "failed"], false],
		// Its cloud may hold a message this conversation does not show.
		["a cloud agent's ended turn", ["failed"], true],
	] as const)(
		"asks again under the same IDs on Retry for %s",
		async (_, states, cloud) => {
			const { fixture, controller, first } = await unconfirmedSend(states, {
				cloud,
			});
			await expect(controller.retryTurn()).rejects.toMatchObject({
				code: "agent_conversation_turn_unconfirmed",
			});
			expect(asked(fixture)).toEqual([first, first]);
			expect(controller.getSnapshot().retryTurnAvailable).toBe(true);
			expect(storedSubmissions.size).toBe(1);
			untouched(fixture);
			controller.stop();
		},
	);

	it("keeps the old send alone for Retry when the new message could not take its place", async () => {
		const { fixture, controller, first } = await unconfirmedSend(["failed"]);
		const [key] = [...storedSubmissions.keys()];
		failingRemovals.left = 1;
		await expect(controller.retryTurn()).rejects.toThrow("store unavailable");
		// Nothing new was sent, and the store holds what it held.
		expect(asked(fixture)).toEqual([first, first]);
		expect([...storedSubmissions.keys()]).toEqual([key]);
		expect(controller.getSnapshot().retryTurnAvailable).toBe(true);
		await controller.retryTurn();
		const sent = asked(fixture);
		expect(sent.slice(0, 3)).toEqual([first, first, first]);
		expect(sent).toHaveLength(4);
		expect(sent[3]?.clientMessageId).not.toBe(first.clientMessageId);
		expect(controller.getSnapshot().retryTurnAvailable).toBe(false);
		expect(storedSubmissions.size).toBe(0);
		controller.stop();
	});

	it("settles a lost answer by what the backend kept: a steer, or a copy the person withdrew", async () => {
		// Steered: the backend keeps it under the running turn's ID.
		const steered = client(running());
		const lost = vi.mocked(steered.transport.deliverInput);
		lost.mockRejectedValueOnce(new Error("response lost"));
		const controller = await started(steered);
		await expect(controller.send("hello")).rejects.toThrow("response lost");
		const [request] = lost.mock.calls[0]!;
		vi.mocked(steered.transport.inspectInput).mockResolvedValue({
			kind: "turn",
			intent: { ...request, turnId: "turn-1" },
			state: "accepted",
		});
		await controller.retryTurn();
		expect(lost).toHaveBeenCalledOnce();
		expect(storedSubmissions.size).toBe(0);
		controller.stop();

		// Queued under its second ID after a refused steer, then withdrawn.
		const withdrawn = client(running());
		vi.mocked(withdrawn.transport.deliverInput)
			.mockRejectedValueOnce(new Error("response lost"))
			.mockResolvedValueOnce("withdrawn");
		const again = await started(withdrawn);
		await expect(again.send("hello")).rejects.toThrow("response lost");
		await again.retryTurn();
		expect(withdrawn.transport.deliverInput).toHaveBeenCalledTimes(2);
		expect(again.getSnapshot().retryTurnAvailable).toBe(false);
		expect(storedSubmissions.size).toBe(0);
		untouched(withdrawn);
	});

	it("asks again under the same IDs for an input retained before the app restarted", async () => {
		const retained: AgentChatSubmission = {
			agentId: "agent-1",
			kind: "start",
			routeAuthority: ROUTE_AUTHORITY,
			inputOrigin: "person",
			request: {
				schemaVersion: 1,
				interactionSessionId: "interaction-1",
				runtime: { runtimeGeneration: "runtime-1", providerEpoch: "query-1" },
				turnId: "chat-turn-earlier",
				clientMessageId: "chat-message-earlier",
				input: "sent before the restart",
				requestedAtMs: 1,
			},
		};
		storedSubmissions.set(agentChatSubmissionKey(retained), retained);
		const fixture = client();
		vi.mocked(fixture.transport.deliverInput).mockResolvedValue("started");
		const controller = await started(fixture);
		expect(controller.getSnapshot().retryTurnAvailable).toBe(true);

		await controller.retryTurn();
		expect(asked(fixture)).toEqual([
			{
				turnId: "chat-turn-earlier",
				clientMessageId: "chat-message-earlier",
				input: "sent before the restart",
				origin: "person",
			},
		]);
		expect(storedSubmissions.size).toBe(0);
		untouched(fixture);
	});

	it("does not send again an input the person withdrew from the queue", async () => {
		const fixture = client();
		const deliver = vi.mocked(fixture.transport.deliverInput);
		deliver.mockRejectedValueOnce(new Error("response lost"));
		const controller = await started(fixture);
		await expect(controller.send("hello")).rejects.toThrow("response lost");
		// The backend had queued it, and the person took it back.
		const [request] = deliver.mock.calls[0]!;
		fixture.queued.set(request.clientMessageId, {
			intent: request,
			state: "canceled",
			timelineCursor: { epoch: "timeline-1", sequence: 9 },
		});

		await controller.retryTurn();
		expect(deliver).toHaveBeenCalledOnce();
		expect(controller.getSnapshot().retryTurnAvailable).toBe(false);
		untouched(fixture);
	});

	it("leaves an approval that waits to the person", async () => {
		const page = running();
		if (page.type !== "page") throw new Error("expected page");
		page.page.pendingRequests = [
			{
				interactionSessionId: "interaction-1",
				runtime: page.page.binding.runtime,
				request: {
					requestId: "approval-1",
					kind: "permission",
					turnId: "turn-1",
					clientMessageId: "message-1",
					payload: {},
					createdAtMs: 1,
				},
			},
		];
		const fixture = client(page);
		vi.mocked(fixture.transport.deliverInput).mockResolvedValue("queued");
		const controller = await started(fixture);
		await controller.send("yes, go ahead");
		expect(asked(fixture)).toMatchObject([{ input: "yes, go ahead" }]);
		expect(controller.getSnapshot().page?.pendingRequests).toHaveLength(1);
		untouched(fixture);
	});

	it("follows the client's own rule on a backend without the operation, and retains nothing twice", async () => {
		const busy = client(running());
		const controller = await started(busy);
		await controller.send("also");
		expect(busy.transport.deliverInput).toHaveBeenCalledOnce();
		expect(inputs(busy.transport.steerTurn)).toEqual(["also"]);
		expect(controller.getSnapshot().retryTurnAvailable).toBe(false);
		expect(storedSubmissions.size).toBe(0);
		const idle = client();
		await (await started(idle)).send("hello");
		expect(inputs(idle.transport.startTurn)).toEqual(["hello"]);
		expect(storedSubmissions.size).toBe(0);
	});
});

import { afterEach, describe, expect, it, vi } from "vitest";
import {
	beginLargeViewReturnToWindow,
	type LargeViewReturnLifecycleRequestBackend,
	type LargeViewReturnLifecycleSourceBackend,
	subscribeLargeViewReturnLifecycleRequests,
} from "./largeViewReturnHandoff";
import { LargeViewReturnSourceCoordinator } from "./largeViewReturnSourceCoordinator";
import { LargeViewReturnSourceTransaction } from "./largeViewReturnTransaction";

const identity = { workspaceId: "workspace-1", sessionId: "session-1" };
const exactIdentity = {
	...identity,
	sourcePaneOwnerId: "desktop-2:agent:1",
};

type PreparePayload = Parameters<
	LargeViewReturnLifecycleRequestBackend["emitPrepare"]
>[1];

function acknowledgement(payload: PreparePayload) {
	return {
		workspaceId: payload.workspaceId,
		sessionId: payload.sessionId,
		generation: payload.generation,
		...(payload.sourcePaneOwnerId
			? { sourcePaneOwnerId: payload.sourcePaneOwnerId }
			: {}),
	};
}

/** A requester whose source acknowledges every prepare after `delayMs`. */
function acknowledgedRequest(delayMs = 0) {
	let ready: ((payload: unknown) => void) | undefined;
	const stop = vi.fn();
	const backend = {
		listenReady: vi.fn(async (listener: (payload: unknown) => void) => {
			ready = listener;
			return stop;
		}),
		emitPrepare: vi.fn(async (_targetWindowLabel: string, payload: PreparePayload) => {
			if (delayMs === 0) ready?.(acknowledgement(payload));
			else setTimeout(() => ready?.(acknowledgement(payload)), delayMs);
		}),
		emitRetired: vi.fn(async () => {}),
	} satisfies LargeViewReturnLifecycleRequestBackend;
	return { backend, stop };
}

/** A requester whose ready listener installs only when the test releases it. */
function stalledRequest() {
	let release!: (stop: () => void) => void;
	const backend = {
		listenReady: vi.fn(
			() =>
				new Promise<() => void>((resolve) => {
					release = resolve;
				}),
		),
		emitPrepare: vi.fn(async () => {}),
		emitRetired: vi.fn(async () => {}),
	} satisfies LargeViewReturnLifecycleRequestBackend;
	return { backend, release: (stop: () => void) => release(stop) };
}

/** A window-level source backend whose prepare events the test delivers. */
function windowSource(
	emitReady: LargeViewReturnLifecycleSourceBackend["emitReady"] = async () => {},
) {
	let prepareListener: ((payload: unknown) => void) | undefined;
	const backend = {
		listenRetired: vi.fn(async () => () => {}),
		listenPrepare: vi.fn(async (listener: (payload: unknown) => void) => {
			prepareListener = listener;
			return vi.fn();
		}),
		emitReady: vi.fn(emitReady),
	} satisfies LargeViewReturnLifecycleSourceBackend;
	return {
		backend,
		listening: () => prepareListener !== undefined,
		deliverPrepare: (payload: unknown) => prepareListener?.(payload),
	};
}

/** The production source composition: one window listener routed by pane. */
function coordinatedSource(
	coordinator: LargeViewReturnSourceCoordinator,
	backend: LargeViewReturnLifecycleSourceBackend,
) {
	return subscribeLargeViewReturnLifecycleRequests(
		{
			prepare: (request) => coordinator.prepare(request),
			retired: (request) => coordinator.retired(request),
		},
		backend,
	);
}

describe("large-view return handoff", () => {
	afterEach(() => vi.useRealTimers());

	it("waits for the matching source acknowledgement", async () => {
		const { backend, stop } = acknowledgedRequest();

		await expect(
			beginLargeViewReturnToWindow(
				identity,
				"win-session-agent-1",
				"main",
				backend,
			),
		).resolves.toMatchObject({ generation: expect.any(String) });
		expect(stop).toHaveBeenCalledOnce();
		expect(backend.emitPrepare).toHaveBeenCalledWith(
			"main",
			expect.objectContaining({
				workspaceId: "workspace-1",
				sessionId: "session-1",
				replyWindowLabel: "win-session-agent-1",
			}),
		);
	});

	it("targets the non-main workspace that opened the large view", async () => {
		const { backend } = acknowledgedRequest();

		await expect(
			beginLargeViewReturnToWindow(
				exactIdentity,
				"win-session-agent-1",
				"win-workspace-2",
				backend,
			),
		).resolves.toBeDefined();
		expect(backend.emitPrepare).toHaveBeenCalledWith(
			"win-workspace-2",
			expect.objectContaining({
				workspaceId: "workspace-1",
				sessionId: "session-1",
				sourcePaneOwnerId: "desktop-2:agent:1",
			}),
		);
	});

	it("delivers retirement only after the prepared generation is explicitly retired", async () => {
		let readyListener: ((payload: unknown) => void) | undefined;
		let prepareListener: ((payload: unknown) => void) | undefined;
		let retiredListener: ((payload: unknown) => void) | undefined;
		const request: LargeViewReturnLifecycleRequestBackend = {
			listenReady: async (listener) => {
				readyListener = listener;
				return () => {};
			},
			emitPrepare: async (_windowLabel, payload) => {
				prepareListener?.(payload);
			},
			emitRetired: async (_windowLabel, payload) => {
				retiredListener?.(payload);
			},
		};
		const source: LargeViewReturnLifecycleSourceBackend = {
			listenPrepare: async (listener) => {
				prepareListener = listener;
				return () => {};
			},
			emitReady: async (_windowLabel, payload) => {
				readyListener?.(payload);
			},
			listenRetired: async (listener) => {
				retiredListener = listener;
				return () => {};
			},
		};
		const retired = vi.fn();
		const stop = subscribeLargeViewReturnLifecycleRequests(
			{ prepare: () => true, retired },
			source,
		);
		await vi.waitFor(() => {
			expect(prepareListener).toBeTypeOf("function");
			expect(retiredListener).toBeTypeOf("function");
		});

		const prepared = await beginLargeViewReturnToWindow(
			exactIdentity,
			"win-session-agent-1",
			"win-workspace-2",
			request,
		);
		expect(prepared).toBeDefined();
		expect(retired).not.toHaveBeenCalled();

		await prepared?.markLargeSurfaceRetired();
		expect(retired).toHaveBeenCalledWith({
			...exactIdentity,
			generation: prepared?.generation,
		});
		stop();
	});

	it("installs the retirement listener before accepting a prepare request", async () => {
		let finishRetiredListener!: (stop: () => void) => void;
		const backend: LargeViewReturnLifecycleSourceBackend = {
			listenRetired: vi.fn(
				() =>
					new Promise<() => void>((resolve) => {
						finishRetiredListener = resolve;
					}),
			),
			listenPrepare: vi.fn(async () => () => {}),
			emitReady: vi.fn(async () => {}),
		};
		const stop = subscribeLargeViewReturnLifecycleRequests(
			{ prepare: () => true, retired: vi.fn() },
			backend,
		);

		expect(backend.listenPrepare).not.toHaveBeenCalled();
		finishRetiredListener(() => {});
		await vi.waitFor(() =>
			expect(backend.listenPrepare).toHaveBeenCalledOnce(),
		);
		stop();
	});

	it("conceals, acknowledges, and completes only the exact opener pane", async () => {
		const sourceWindow = windowSource();
		const firstVisibility = { conceal: vi.fn(), reveal: vi.fn() };
		const openerVisibility = { conceal: vi.fn(), reveal: vi.fn() };
		const first = new LargeViewReturnSourceTransaction(firstVisibility);
		const opener = new LargeViewReturnSourceTransaction(openerVisibility);
		const coordinator = new LargeViewReturnSourceCoordinator(() => true);
		coordinator.register({
			...exactIdentity,
			legacyEligible: () => true,
			prepare: (generation) => opener.prepare(generation),
		});
		// The newest same-session registration is not the opener.
		coordinator.register({
			...identity,
			sourcePaneOwnerId: "desktop-2:agent:replica",
			legacyEligible: () => true,
			prepare: (generation) => first.prepare(generation),
		});
		const stop = coordinatedSource(coordinator, sourceWindow.backend);
		await vi.waitFor(() => expect(sourceWindow.listening()).toBe(true));

		sourceWindow.deliverPrepare({
			...exactIdentity,
			generation: "return-exact",
			replyWindowLabel: "win-session-agent-1",
			expiresAtMs: Date.now() + 1_000,
		});

		await vi.waitFor(() =>
			expect(sourceWindow.backend.emitReady).toHaveBeenCalledOnce(),
		);
		expect(firstVisibility.conceal).not.toHaveBeenCalled();
		expect(first.currentGeneration()).toBeUndefined();
		expect(openerVisibility.conceal).toHaveBeenCalledOnce();
		expect(opener.currentGeneration()).toBe("return-exact");
		expect(sourceWindow.backend.emitReady).toHaveBeenCalledWith(
			"win-session-agent-1",
			{ ...exactIdentity, generation: "return-exact" },
		);
		expect(first.complete("return-exact")).toBe(false);
		expect(opener.complete("return-exact")).toBe(true);
		expect(firstVisibility.reveal).not.toHaveBeenCalled();
		expect(openerVisibility.reveal).toHaveBeenCalledOnce();
		stop();
		coordinator.dispose();
	});

	it("fails open and retires a late subscription", async () => {
		vi.useFakeTimers();
		const stop = vi.fn();
		const { backend, release } = stalledRequest();
		const result = beginLargeViewReturnToWindow(
			identity,
			"win-session-agent-1",
			"main",
			backend,
			100,
		);

		await vi.advanceTimersByTimeAsync(100);
		await expect(result).resolves.toBeUndefined();
		release(stop);
		await vi.runAllTimersAsync();
		expect(stop).toHaveBeenCalledOnce();
		expect(backend.emitPrepare).not.toHaveBeenCalled();
	});

	it("keeps the source expiry tied to the requester's original deadline", async () => {
		vi.useFakeTimers();
		vi.setSystemTime(1_000);
		const { backend, release } = stalledRequest();
		const result = beginLargeViewReturnToWindow(
			identity,
			"win-session-agent-1",
			"main",
			backend,
			100,
		);

		await vi.advanceTimersByTimeAsync(90);
		release(vi.fn());
		await Promise.resolve();
		expect(backend.emitPrepare).toHaveBeenCalledWith(
			"main",
			expect.objectContaining({ expiresAtMs: 1_100 }),
		);
		await vi.advanceTimersByTimeAsync(10);
		await expect(result).resolves.toBeUndefined();
	});

	it("allows an inactive source pane one close budget to remount", async () => {
		vi.useFakeTimers();
		const { backend } = acknowledgedRequest(500);
		const result = beginLargeViewReturnToWindow(
			exactIdentity,
			"win-session-agent-1",
			"win-workspace-2",
			backend,
		);

		await vi.advanceTimersByTimeAsync(500);
		await expect(result).resolves.toBeDefined();
	});

	it("acknowledges only the matching eligible source", async () => {
		const sourceWindow = windowSource();
		const prepare = vi.fn(() => true);
		const coordinator = new LargeViewReturnSourceCoordinator(() => true);
		coordinator.register({
			...identity,
			sourcePaneOwnerId: "desktop-1:agent:1",
			legacyEligible: () => true,
			prepare,
		});
		coordinatedSource(coordinator, sourceWindow.backend);
		await vi.waitFor(() => expect(sourceWindow.listening()).toBe(true));

		sourceWindow.deliverPrepare({
			workspaceId: "other-workspace",
			sessionId: "session-1",
			generation: "return-wrong",
			replyWindowLabel: "win-session-agent-1",
			expiresAtMs: Date.now() + 1_000,
		});
		sourceWindow.deliverPrepare({
			...identity,
			generation: "return-1",
			replyWindowLabel: "win-session-agent-1",
			expiresAtMs: Date.now() + 1_000,
		});

		await vi.waitFor(() =>
			expect(sourceWindow.backend.emitReady).toHaveBeenCalledOnce(),
		);
		expect(prepare).toHaveBeenCalledOnce();
		expect(prepare).toHaveBeenCalledWith("return-1");
		expect(sourceWindow.backend.emitReady).toHaveBeenCalledWith(
			"win-session-agent-1",
			{ ...identity, generation: "return-1" },
		);
		coordinator.dispose();
	});

	it("ignores a prepare event that arrives after the requester deadline", async () => {
		const sourceWindow = windowSource();
		const prepare = vi.fn(() => true);
		subscribeLargeViewReturnLifecycleRequests(
			{ prepare, retired: vi.fn() },
			sourceWindow.backend,
			() => 500,
		);
		await vi.waitFor(() => expect(sourceWindow.listening()).toBe(true));

		sourceWindow.deliverPrepare({
			...identity,
			generation: "return-too-late",
			replyWindowLabel: "win-session-agent-1",
			expiresAtMs: 499,
		});

		expect(prepare).not.toHaveBeenCalled();
		expect(sourceWindow.backend.emitReady).not.toHaveBeenCalled();
	});

	it("rolls back concealment when the acknowledgement cannot be delivered", async () => {
		const sourceWindow = windowSource(async () => {
			throw new Error("reply window closed");
		});
		const visibility = { conceal: vi.fn(), reveal: vi.fn() };
		const transaction = new LargeViewReturnSourceTransaction(visibility);
		subscribeLargeViewReturnLifecycleRequests(
			{
				prepare: ({ generation }) => {
					if (!transaction.prepare(generation)) return false;
					return () => transaction.complete(generation);
				},
				retired: vi.fn(),
			},
			sourceWindow.backend,
		);
		await vi.waitFor(() => expect(sourceWindow.listening()).toBe(true));

		sourceWindow.deliverPrepare({
			...identity,
			generation: "return-orphaned",
			replyWindowLabel: "closed-window",
			expiresAtMs: Date.now() + 1_000,
		});
		await vi.waitFor(() => expect(visibility.reveal).toHaveBeenCalledOnce());

		expect(visibility.conceal).toHaveBeenCalledOnce();
		expect(transaction.currentGeneration()).toBeUndefined();
	});
});

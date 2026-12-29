import { describe, expect, it, vi } from "vitest";
import type { QueuedStartListSnapshot } from "@/lib/ipc/dureAgentStartQueue";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import {
	installWorkStartQueueRuntime,
	START_QUEUE_FAILED_READS_KEPT,
	watchWorkStartQueueProfile,
} from "./workStartQueueRuntime";
import type { BackendStartQueueState } from "./workStartQueueStore";

const authority = testDureBackendRouteAuthority("local", "gen-1", "local");

function snapshot(queueIds: string[]): QueuedStartListSnapshot {
	return {
		items: queueIds.map((queueId, index) => ({
			queueId,
			idempotencyKey: `key-${queueId}`,
			position: index + 1,
			title: queueId,
			projectName: null,
			providerId: "claude",
			accountName: null,
			model: null,
			effort: null,
			permissionMode: null,
			notePreview: queueId,
			createdAtMs: 1_000,
			updatedAtMs: 1_000,
			waitReason: null,
			canStartNow: true,
			unreadable: false,
		})),
		room: {
			workingAgents: 2,
			maxWorking: 4,
			configuredMaxWorking: null,
			autoMaxWorking: 4,
			loadLevel: "normal",
			memoryLevel: "normal",
		},
		routeAuthority: authority,
	};
}

describe("workStartQueueRuntime", () => {
	it("publishes snapshots, marks older backends unsupported, and retains data across transient failures", async () => {
		let tick: (() => void) | undefined;
		let refreshCb: ((profileId?: string) => void) | undefined;
		const published = new Map<string, BackendStartQueueState>();
		const readQueue = vi
			.fn<(profileId: string) => Promise<QueuedStartListSnapshot | undefined>>()
			.mockImplementation(async (profileId) => {
				if (profileId === "old-ssh") return undefined;
				return snapshot(["q-1"]);
			});

		const stop = installWorkStartQueueRuntime({
			readProfiles: () => ["local", "old-ssh"],
			subscribe: () => () => {},
			readQueue,
			awaited: () => false,
			publish: (profileId, next) => published.set(profileId, next),
			remove: (profileId) => published.delete(profileId),
			subscribeRefresh: (listener) => {
				refreshCb = listener;
				return () => {
					refreshCb = undefined;
				};
			},
			setInterval: (listener) => {
				tick = listener;
				return 1 as unknown as ReturnType<typeof setInterval>;
			},
			clearInterval: () => {},
		});

		await vi.waitFor(() => {
			expect(published.get("local")?.supported).toBe(true);
			expect(published.get("old-ssh")?.supported).toBe(false);
		});
		expect(published.get("local")?.items.map((item) => item.queueId)).toEqual([
			"q-1",
		]);

		// Keep previous snapshot for START_QUEUE_FAILED_READS_KEPT consecutive failures, then clear.
		readQueue.mockRejectedValue(new Error("transient"));
		let expectedCalls = readQueue.mock.calls.length;
		for (let i = 0; i < START_QUEUE_FAILED_READS_KEPT; i += 1) {
			tick?.();
			expectedCalls += 2; // local + old-ssh
			await vi.waitFor(() =>
				expect(readQueue.mock.calls.length).toBeGreaterThanOrEqual(expectedCalls),
			);
			await new Promise((resolve) => setTimeout(resolve, 0));
			expect(published.get("local")?.items).toHaveLength(1);
		}
		tick?.();
		await vi.waitFor(() => {
			expect(published.get("local")?.supported).toBe(false);
			expect(published.get("local")?.items).toEqual([]);
		});

		// Explicit refresh recovers immediately when backend responds again.
		readQueue.mockResolvedValue(snapshot(["q-2"]));
		refreshCb?.("local");
		await vi.waitFor(() => {
			expect(published.get("local")?.items.map((item) => item.queueId)).toEqual([
				"q-2",
			]);
		});

		stop();
	});

	it("skips interval polling while hidden and releases watched profiles on cleanup", async () => {
		let tick: (() => void) | undefined;
		let hidden = false;
		const watched: string[] = [];
		const readQueue = vi
			.fn<(profileId: string) => Promise<QueuedStartListSnapshot | undefined>>()
			.mockResolvedValue(snapshot([]));

		const stop = installWorkStartQueueRuntime({
			readProfiles: () => ["local", ...watched],
			subscribe: () => () => {},
			readQueue,
			awaited: () => false,
			publish: () => {},
			remove: () => {},
			subscribeRefresh: () => () => {},
			setInterval: (listener) => {
				tick = listener;
				return 1 as unknown as ReturnType<typeof setInterval>;
			},
			clearInterval: () => {},
			isHidden: () => hidden,
		});

		await vi.waitFor(() => expect(readQueue).toHaveBeenCalledTimes(1));

		hidden = true;
		tick?.();
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(readQueue).toHaveBeenCalledTimes(1);

		hidden = false;
		tick?.();
		await vi.waitFor(() => expect(readQueue).toHaveBeenCalledTimes(2));

		// Refcounted watch cleanup removes the profile once all callers release it.
		const unwatch1 = watchWorkStartQueueProfile("ssh-temp");
		const unwatch2 = watchWorkStartQueueProfile("ssh-temp");
		unwatch1();
		unwatch2();
		unwatch2(); // idempotent

		stop();
	});
});

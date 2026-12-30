// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { installAgentAttentionWatch } from "@/lib/agents/agentAttentionWatch";
import {
	installAgentWorkTimeStats,
	WORK_TIME_FLUSH_INTERVAL_MS,
} from "@/lib/agents/agentWorkTimeStats";
import {
	type AgentChatSubmission,
	agentChatSubmissionKey,
} from "@/lib/agents/chat/agentChatSubmission";
import {
	agentChatSubmissionStore,
	DURABLE_CHAT_SUBMISSIONS_STORE_NAME,
	durableChatSubmissionsStorage,
	migrateLegacyChatSubmissionsIfNeeded,
} from "@/lib/agents/chat/agentChatSubmissionStore";
import { settleDurableAppState } from "@/lib/persistence/durableAppStateSettlement";
import { DURABLE_APP_STORE_NAME, PERSIST_VERSION } from "@/lib/persistence/durableAppStoreName";
import {
	DurableWriteCoordinator,
	type ExclusiveLockAuthority,
} from "@/lib/persistence/durableWriteCoordinator";
import { DurableWriteNumbers } from "@/lib/persistence/durableWriteNumbers";
import {
	normalizePersistedState,
} from "@/lib/persistence/persistedAppState";
import { createReferenceAwareLocalStorage } from "@/lib/persistence/persistStorage";
import {
	APP_STATS_STORE_NAME,
	flushAppStatsStorage,
	migrateLegacyAppStatsIfNeeded,
	readInitialAppStats,
	rehydrateAppStatsFromDurableStorage,
} from "@/lib/settings/appStatsStorage";
import { writeAlertMarks } from "@/lib/team/chatAlertMarks";
import {
	resetDesktopVisibilityLeasesForTest,
	writeDesktopVisibilityLease,
} from "@/lib/workspace/desktop/desktopVisibilityLease";
import {
	applyRehydratedAppStats,
	durableAppStorage,
	useStore,
} from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const events = vi.hoisted(() => {
	const listeners = new Set<(event: { payload: unknown }) => void>();
	return {
		async emitWhenReady(_event: string, payload: unknown) {
			for (const listener of listeners) listener({ payload });
		},
		async listenWhenReady(
			_event: string,
			listener: (event: { payload: unknown }) => void,
		) {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
	};
});
vi.mock("@/lib/platform/tauriBridge", () => events);

function submission(id: string): AgentChatSubmission {
	return {
		agentId: "agent-1",
		kind: "start",
		routeAuthority: testDureBackendRouteAuthority("backend", "generation-1"),
		request: {
			schemaVersion: 1,
			interactionSessionId: "interaction-1",
			clientMessageId: id,
			turnId: `turn-${id}`,
			input: `input ${id}`,
			requestedAtMs: 1,
			runtime: { runtimeGeneration: "runtime-1", providerEpoch: "epoch-1" },
		},
	};
}

class DelayedLockAuthority implements ExclusiveLockAuthority {
	private releaseFirst: (() => void) | undefined;
	requests = 0;

	request<T>(_name: string, operation: () => Promise<T> | T): Promise<T> {
		this.requests += 1;
		if (this.requests !== 1) return Promise.resolve().then(operation);
		return new Promise<T>((resolve, reject) => {
			this.releaseFirst = () => {
				Promise.resolve().then(operation).then(resolve, reject);
			};
		});
	}

	release(): void {
		const fn = this.releaseFirst;
		this.releaseFirst = undefined;
		fn?.();
	}
}

describe("localStorage write budget under active multi-agent load (#5271)", () => {
	const stops: Array<() => void> = [];

	beforeEach(async () => {
		await durableAppStorage.flush();
		await flushAppStatsStorage();
		await durableChatSubmissionsStorage.flush();
		localStorage.clear();
		resetDesktopVisibilityLeasesForTest();
	});

	afterEach(() => {
		for (const stop of stops.splice(0).reverse()) stop();
		vi.useRealTimers();
	});

	it("keeps active-workload writes tiny across 100 agents, heartbeats, alert marks and chat sends", async () => {
		vi.useFakeTimers();
		vi.setSystemTime(new Date("2026-12-29T00:00:00.000Z"));

		// Seed 100 agents so `agent-ide` is a realistic large payload.
		const agents = Array.from({ length: 100 }, (_, i) =>
			agentFixture({
				id: `agent-${i}`,
				name: `worker-${i}`,
				sessionId: `session-${i}`,
				worktreePath: `/Users/dev/repos/workspace/.worktrees/worker-${i}`,
				branch: `agent/worker-${i}`,
			}),
		);
		useStore.setState({
			agents,
			agentActivity: Object.fromEntries(agents.map((a) => [a.id, "waiting"])),
		});
		applyRehydratedAppStats({
			agentsStarted: 100,
			prsCreated: 5,
			activeMs: 0,
			since: 1,
		});
		useAgentAttention.setState({ displayStates: {} });
		await vi.advanceTimersByTimeAsync(0);
		await flushAppStatsStorage();

		stops.push(installAgentAttentionWatch());
		stops.push(installAgentWorkTimeStats());

		const writes: Array<{ key: string; bytes: number }> = [];
		const origSetItem = localStorage.setItem.bind(localStorage);
		const activeSpy = vi
			.spyOn(localStorage, "setItem")
			.mockImplementation((key: string, value: string) => {
				writes.push({ key, bytes: value.length });
				return origSetItem(key, value);
			});

		try {
			// Simulate 10 minutes of active app usage:
			// - 300 visibility lease heartbeats (every 2s for 10 min)
			// - 20 agents finishing work stretches across the 10 minutes
			// - 50 repeated unchanged alert mark observations
			// - 5 chat message sends (put + remove)
			for (let second = 0; second < 600; second += 2) {
				writeDesktopVisibilityLease({
					schemaVersion: 1,
					windowLabel: "main",
					desktopId: "desk-1",
					visible: true,
					mountedDesktopIds: ["desk-1", "desk-2"],
					updatedAtMs: Date.now(),
				});
				if (second % 30 === 0) {
					const idx = (second / 30) % 20;
					useStore.getState().setAgentActivity(`agent-${idx}`, "working");
				}
				if (second % 30 === 10) {
					const idx = Math.floor(second / 30) % 20;
					useStore.getState().setAgentActivity(`agent-${idx}`, "waiting");
				}
				vi.advanceTimersByTime(2_000);
			}
			await flushAppStatsStorage();

			const listed = Array.from({ length: 100 }, (_, i) => `conv-${i}`);
			const marks = new Map(listed.map((id, i) => [id, i + 1]));
			for (let i = 0; i < 50; i += 1) {
				writeAlertMarks("org-1", { marks }, listed, { channel: "stable" });
			}

			for (let i = 0; i < 5; i += 1) {
				const sub = submission(`msg-${i}`);
				await agentChatSubmissionStore.put(sub);
				await agentChatSubmissionStore.remove(sub);
			}
		} finally {
			activeSpy.mockRestore();
		}

		// Zero full `agent-ide` rewrites from work-time ticks, visibility leases,
		// alert marks, or chat submissions.
		expect(
			writes.filter((w) => w.key === DURABLE_APP_STORE_NAME),
		).toHaveLength(0);
		// Zero visibility-lease writes to localStorage.
		expect(
			writes.filter((w) => w.key.includes("desktop-visibility-lease")),
		).toHaveLength(0);
		// Stats actually flushed at 5-minute intervals (non-vacuous), ~80 B each.
		const statsWrites = writes.filter((w) => w.key === APP_STATS_STORE_NAME);
		expect(statsWrites.length).toBeGreaterThanOrEqual(1);
		expect(statsWrites.length).toBeLessThanOrEqual(
			Math.ceil(600_000 / WORK_TIME_FLUSH_INTERVAL_MS),
		);
		for (const w of statsWrites) expect(w.bytes).toBeLessThan(256);
		// Alert marks written once despite 50 identical calls.
		const alertWrites = writes.filter((w) => w.key.includes("alertMarks"));
		expect(alertWrites).toHaveLength(1);
		// Total bytes written over 10 minutes stays well under 32 KB (was ~45 MB).
		const totalBytes = writes.reduce((sum, w) => sum + w.bytes, 0);
		expect(totalBytes).toBeLessThan(32 * 1024);
		expect(
			writes.some((w) => w.key === DURABLE_CHAT_SUBMISSIONS_STORE_NAME),
		).toBe(true);
	});

	it("migrates legacy stats from agent-ide and never loses or regresses concurrent increments", async () => {
		localStorage.setItem(
			DURABLE_APP_STORE_NAME,
			JSON.stringify({
				version: 11,
				state: {
					...normalizePersistedState({}),
					stats: {
						agentsStarted: 100,
						prsCreated: 7,
						activeMs: 90_000,
						since: 1_700_000_000_000,
					},
				},
			}),
		);
		expect(readInitialAppStats()).toEqual({
			agentsStarted: 100,
			prsCreated: 7,
			activeMs: 90_000,
			since: 1_700_000_000_000,
		});
		await flushAppStatsStorage();

		// Simulate Window 1 advancing migrated stats from 100 -> 105 while Window 2's
		// local store still showed 100, then Window 2 bumping +1.
		localStorage.setItem(
			APP_STATS_STORE_NAME,
			JSON.stringify({
				version: 1,
				state: {
					stats: {
						agentsStarted: 105,
						prsCreated: 7,
						activeMs: 90_000,
						since: 1_700_000_000_000,
					},
				},
			}),
		);
		applyRehydratedAppStats({
			agentsStarted: 100,
			prsCreated: 7,
			activeMs: 90_000,
			since: 1_700_000_000_000,
		});
		useStore.getState().bumpStats({ agentsStarted: 1 });
		await flushAppStatsStorage();
		const stored = JSON.parse(
			localStorage.getItem(APP_STATS_STORE_NAME) ?? "{}",
		) as { state: { stats: { agentsStarted: number } } };
		// Must add +1 onto authoritative 105 (= 106), never regress to 101.
		expect(stored.state.stats.agentsStarted).toBe(106);
		expect(useStore.getState().stats.agentsStarted).toBe(106);

		// Direct `useStore.setState({ stats })` updates also persist transactionally.
		useStore.setState((s) => ({
			stats: { ...s.stats, agentsStarted: s.stats.agentsStarted + 2 },
		}));
		await flushAppStatsStorage();
		const afterDirect = JSON.parse(
			localStorage.getItem(APP_STATS_STORE_NAME) ?? "{}",
		) as { state: { stats: { agentsStarted: number } } };
		expect(afterDirect.state.stats.agentsStarted).toBe(108);

		// A failed counter write must never block settleDurableAppState (window
		// close, restart, or agent registration), and the pending delta retries once
		// storage succeeds again.
		const origSetItem = localStorage.setItem.bind(localStorage);
		const failStats = vi
			.spyOn(localStorage, "setItem")
			.mockImplementation((key: string, value: string) => {
				if (key === APP_STATS_STORE_NAME) throw new Error("quota exceeded");
				return origSetItem(key, value);
			});
		try {
			useStore.getState().bumpStats({ agentsStarted: 1 });
			await expect(settleDurableAppState()).resolves.toBeDefined();
		} finally {
			failStats.mockRestore();
		}
		await flushAppStatsStorage();
		const afterRetry = JSON.parse(
			localStorage.getItem(APP_STATS_STORE_NAME) ?? "{}",
		) as { state: { stats: { agentsStarted: number } } };
		expect(afterRetry.state.stats.agentsStarted).toBe(109);
	});

	it("skips superseded queued projections and avoids write-number churn on read-only reconcile", async () => {
		const backing = new Map<string, string>();
		const writes: string[] = [];
		const storage = {
			getItem: (k: string) => backing.get(k) ?? null,
			setItem: (k: string, v: string) => {
				backing.set(k, v);
				writes.push(k);
			},
			removeItem: (k: string) => {
				backing.delete(k);
			},
		};
		let nextNum = 0;
		const take = vi.fn(async (_store: string, shown: number) => {
			nextNum = Math.max(nextNum, shown) + 1;
			return nextNum;
		});
		const newest = vi.fn(async (_store: string, shown: number) => {
			nextNum = Math.max(nextNum, shown);
			return nextNum;
		});
		const numbers = new DurableWriteNumbers({
			authority: () => ({ take, newest, unseen: async () => 1 }),
			storage: () => storage,
		});
		const authority = new DelayedLockAuthority();
		const coordinator = new DurableWriteCoordinator(authority, numbers);
		const persisted = createReferenceAwareLocalStorage<{ count: number }>({
			coordinator,
			storage,
		});

		// Queue 25 rapid updates while the first lock is held.
		persisted.setItem("demo", { version: 1, state: { count: 1 } });
		await vi.waitFor(() => expect(authority.requests).toBe(1));
		for (let i = 2; i <= 25; i += 1) {
			persisted.setItem("demo", { version: 1, state: { count: i } });
		}
		authority.release();
		await persisted.flush();

		// Only the final state is written after the in-flight first turn finishes.
		expect(JSON.parse(backing.get("demo") ?? "{}")).toEqual({
			version: 1,
			state: { count: 25 },
		});
		// 2 lock acquisitions at most (the initial in-flight turn + the final state),
		// not 25.
		expect(authority.requests).toBeLessThanOrEqual(2);

		// A read-only reconcile (no dirty projection) must not call `take` or write
		// a `:write-number` key.
		writes.length = 0;
		take.mockClear();
		await persisted.reconcile("demo");
		expect(take).not.toHaveBeenCalled();
		expect(writes).toEqual([]);
	});

	it.each([PERSIST_VERSION, 11])("eagerly migrates legacy stats and chatSubmissions before an agent-ide write strips them (v%i)", async (version) => {
		const legacySub = submission("legacy-1");
		const legacyKey = agentChatSubmissionKey(legacySub);
		localStorage.setItem(
			DURABLE_APP_STORE_NAME,
			JSON.stringify({
				version,
				state: {
					...normalizePersistedState({}),
					stats: {
						agentsStarted: 17,
						prsCreated: 3,
						activeMs: 45_000,
						since: 1_700_000_000_000,
					},
					chatSubmissions: { [legacyKey]: legacySub },
				},
			}),
		);

		expect(await migrateLegacyAppStatsIfNeeded()).toBe(true);
		expect(await migrateLegacyChatSubmissionsIfNeeded()).toBe(true);

		// Hydrate the older document as at startup. Otherwise its different
		// version is a concurrent write and must survive an unrelated edit.
		if (version !== PERSIST_VERSION) await useStore.persist.rehydrate();

		// Now an unrelated agent-ide write strips stats & chatSubmissions from agent-ide.
		useStore.getState().setFileTreeSelected("/repo", "/repo/main.ts");
		await durableAppStorage.flush();
		const appStored = JSON.parse(
			localStorage.getItem(DURABLE_APP_STORE_NAME) ?? "{}",
		) as { version: number; state?: Record<string, unknown> };
		expect(appStored.version).toBe(PERSIST_VERSION);
		expect(appStored.state?.defaultProviderUpgrade).toBe(version === 11 ? "pending" : undefined);
		expect(appStored.state?.stats).toBeUndefined();
		expect(appStored.state?.chatSubmissions).toBeUndefined();

		// Both dedicated stores retained the upgraded data.
		expect(readInitialAppStats()).toEqual({
			agentsStarted: 17,
			prsCreated: 3,
			activeMs: 45_000,
			since: 1_700_000_000_000,
		});
		expect(
			await agentChatSubmissionStore.list("agent-1", "interaction-1"),
		).toEqual([legacySub]);

		// Repeated list() calls with no chat-submissions key must not re-parse agent-ide.
		localStorage.removeItem(DURABLE_CHAT_SUBMISSIONS_STORE_NAME);
		const parseSpy = vi.spyOn(JSON, "parse");
		try {
			for (let i = 0; i < 10; i += 1) {
				expect(
					await agentChatSubmissionStore.list("agent-1", "interaction-1"),
				).toEqual([]);
			}
			expect(parseSpy).not.toHaveBeenCalled();
		} finally {
			parseSpy.mockRestore();
		}
	});

	it("rehydrates cross-window stats without double-counting subsequent bumps", async () => {
		// Window 1 starts at 10 agentsStarted.
		localStorage.setItem(
			APP_STATS_STORE_NAME,
			JSON.stringify({
				version: 1,
				state: {
					stats: { agentsStarted: 10, prsCreated: 0, activeMs: 0, since: 100 },
				},
			}),
		);
		await rehydrateAppStatsFromDurableStorage(applyRehydratedAppStats);
		expect(useStore.getState().stats.agentsStarted).toBe(10);

		// Window 2 commits +5 directly to storage (15).
		localStorage.setItem(
			APP_STATS_STORE_NAME,
			JSON.stringify({
				version: 1,
				state: {
					stats: { agentsStarted: 15, prsCreated: 0, activeMs: 0, since: 100 },
				},
			}),
		);
		// Window 1 rehydrates from storage (must advance localAncestorValue to 15).
		await rehydrateAppStatsFromDurableStorage(applyRehydratedAppStats);
		expect(useStore.getState().stats.agentsStarted).toBe(15);

		// Window 1 now bumps +1 (16). Transactional delta adds +1 onto authoritative 15.
		useStore.getState().bumpStats({ agentsStarted: 1 });
		await flushAppStatsStorage();
		const stored = JSON.parse(
			localStorage.getItem(APP_STATS_STORE_NAME) ?? "{}",
		) as { state: { stats: { agentsStarted: number } } };
		expect(stored.state.stats.agentsStarted).toBe(16);
	});

	it("preserves FIFO ordering across a transact barrier and never clears errors on skipped turns", async () => {
		const backing = new Map<string, string>();
		const storage = {
			getItem: (k: string) => backing.get(k) ?? null,
			setItem: (k: string, v: string) => {
				backing.set(k, v);
			},
			removeItem: (k: string) => {
				backing.delete(k);
			},
		};
		const authority = new DelayedLockAuthority();
		const coordinator = new DurableWriteCoordinator(authority);
		const persisted = createReferenceAwareLocalStorage<{ count: number }>({
			coordinator,
			storage,
			convergeState: (_base, local) => local,
		});

		// Queue A (holds lock), B (before barrier), transact T (barrier), C (after barrier).
		let seenByTransact: number | undefined;
		persisted.setItem("demo", { version: 1, state: { count: 1 } });
		await vi.waitFor(() => expect(authority.requests).toBe(1));
		persisted.setItem("demo", { version: 1, state: { count: 2 } });
		const tx = persisted.transact("demo", (current) => {
			seenByTransact = current?.state.count;
			return {
				value: { version: 1, state: { count: (current?.state.count ?? 0) + 10 } },
				result: undefined,
			};
		});
		persisted.setItem("demo", { version: 1, state: { count: 99 } });

		authority.release();
		await tx;
		await persisted.flush();
		// B (count=2) must commit before transact T, never skipped because of C!
		expect(seenByTransact).toBe(2);
		expect(JSON.parse(backing.get("demo") ?? "{}")).toEqual({
			version: 1,
			state: { count: 99 },
		});

		// A skipped turn via `shouldSkip` must NOT clear a prior failed domain.
		const scope = {};
		const coord2 = new DurableWriteCoordinator({
			request: (_name, op) => Promise.resolve().then(op),
		});
		await expect(
			coord2.run(
				"demo",
				() => {
					throw new Error("boom");
				},
				{ failureScope: scope, failureDomain: "projection" },
			),
		).rejects.toThrow("boom");
		await coord2.run("demo", () => undefined, {
			failureScope: scope,
			failureDomain: "projection",
			clearsFailureDomains: ["projection"],
			shouldSkip: () => true,
		});
		await expect(coord2.flush(scope)).rejects.toThrow("boom");
		// A real (non-skipped) turn clears the domain as expected.
		await coord2.run("demo", () => undefined, {
			failureScope: scope,
			failureDomain: "projection",
			clearsFailureDomains: ["projection"],
			shouldSkip: () => false,
		});
		await expect(coord2.flush(scope)).resolves.toBeUndefined();
	});
});

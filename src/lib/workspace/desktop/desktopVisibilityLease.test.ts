// @vitest-environment jsdom

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const ipc = vi.hoisted(() => ({
	label: "main",
	setNative: vi.fn<(...args: unknown[]) => Promise<void>>(async () => {}),
	removeNative: vi.fn<() => Promise<void>>(async () => {}),
	listNative: vi.fn<() => Promise<readonly unknown[] | null>>(async () => []),
	listenNative: vi.fn<
		(listener: () => void) => Promise<() => void>
	>(async () => () => {}),
}));

vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: ipc.label }),
}));
vi.mock("@/lib/ipc/windowVisibility", () => ({
	setNativeDesktopVisibilityLease: ipc.setNative,
	removeNativeDesktopVisibilityLease: ipc.removeNative,
	listNativeDesktopVisibilityLeases: ipc.listNative,
	listenNativeDesktopVisibilityLeasesChanged: ipc.listenNative,
}));

import {
	assessDesktopVisibilityLeases,
	DESKTOP_VISIBILITY_LEASE_TTL_MS,
	isDesktopWorkspaceWindowLabel,
	parseDesktopVisibilityLease,
	readDesktopVisibilityLease,
	removeDesktopVisibilityLease,
	resetDesktopVisibilityLeasesForTest,
	syncDesktopVisibilityLeasesFromNative,
	writeDesktopVisibilityLease,
} from "@/lib/workspace/desktop/desktopVisibilityLease";
import { useSpacesOtherWindowsMount } from "@/lib/workspace/desktop/useSpacesOtherWindowsMount";

function setTauriMode(enabled: boolean): void {
	const win = window as unknown as Record<string, unknown>;
	if (enabled) win.__TAURI_INTERNALS__ = {};
	else delete win.__TAURI_INTERNALS__;
}

beforeEach(() => {
	setTauriMode(false);
	ipc.label = "main";
	ipc.setNative.mockReset().mockResolvedValue(undefined);
	ipc.removeNative.mockReset().mockResolvedValue(undefined);
	ipc.listNative.mockReset().mockResolvedValue([]);
	ipc.listenNative.mockReset().mockResolvedValue(() => {});
	localStorage.clear();
	resetDesktopVisibilityLeasesForTest();
});

afterEach(() => {
	cleanup();
	setTauriMode(false);
	vi.useRealTimers();
});

describe("desktop visibility leases", () => {
	it("recognizes only windows that can render a workspace desktop", () => {
		expect(isDesktopWorkspaceWindowLabel("main")).toBe(true);
		expect(isDesktopWorkspaceWindowLabel("win-1722330000000-0")).toBe(true);
		expect(isDesktopWorkspaceWindowLabel("win-popout-desktop-1")).toBe(true);
		expect(isDesktopWorkspaceWindowLabel("win-diff-agent-1")).toBe(false);
		expect(isDesktopWorkspaceWindowLabel("win-source-control")).toBe(false);
	});

	it("fails closed when any live workspace window has no fresh lease", () => {
		const now = 10_000;
		writeDesktopVisibilityLease({
			schemaVersion: 1,
			windowLabel: "main",
			desktopId: "desktop-main",
			visible: true,
			updatedAtMs: now,
		});

		expect(
			assessDesktopVisibilityLeases(["main", "win-1722330000000-0"], now),
		).toEqual({ complete: false, reason: "missing_window_lease" });

		writeDesktopVisibilityLease({
			schemaVersion: 1,
			windowLabel: "win-1722330000000-0",
			desktopId: "desktop-second",
			visible: true,
			updatedAtMs: now - DESKTOP_VISIBILITY_LEASE_TTL_MS - 1,
		});
		expect(
			assessDesktopVisibilityLeases(["main", "win-1722330000000-0"], now),
		).toEqual({ complete: false, reason: "stale_window_lease" });
	});

	it("protects every visible desktop and ignores a minimized window only after a fresh report", () => {
		const now = 20_000;
		for (const lease of [
			{
				schemaVersion: 1 as const,
				windowLabel: "main",
				desktopId: "desktop-main",
				visible: true,
				updatedAtMs: now,
			},
			{
				schemaVersion: 1 as const,
				windowLabel: "win-popout-desktop-2",
				desktopId: "desktop-popout",
				visible: false,
				updatedAtMs: now,
			},
		]) {
			writeDesktopVisibilityLease(lease);
		}

		const assessment = assessDesktopVisibilityLeases(
			["main", "win-popout-desktop-2"],
			now,
		);
		expect(assessment.complete).toBe(true);
		if (assessment.complete) {
			expect([...assessment.visibleDesktopIds]).toEqual(["desktop-main"]);
		}
	});

	it("protects a natively visible window when its publisher still says minimized", () => {
		const now = 30_000;
		writeDesktopVisibilityLease({
			schemaVersion: 1,
			windowLabel: "main",
			desktopId: "desktop-main",
			visible: false,
			updatedAtMs: now,
		});

		const assessment = assessDesktopVisibilityLeases(
			["main"],
			now,
			new Set(["main"]),
		);

		expect(assessment.complete).toBe(true);
		if (assessment.complete) {
			expect([...assessment.visibleDesktopIds]).toEqual(["desktop-main"]);
		}
	});

	it("does not let a stale hidden popout block a fresh visible desktop", () => {
		const now = 40_000;
		writeDesktopVisibilityLease({
			schemaVersion: 1,
			windowLabel: "main",
			desktopId: "desktop-main",
			visible: true,
			updatedAtMs: now,
		});
		writeDesktopVisibilityLease({
			schemaVersion: 1,
			windowLabel: "win-popout-old",
			desktopId: "desktop-old",
			visible: true,
			updatedAtMs: now - DESKTOP_VISIBILITY_LEASE_TTL_MS - 1,
		});

		const assessment = assessDesktopVisibilityLeases(
			["main", "win-popout-old"],
			now,
			new Set(["main"]),
		);

		expect(assessment.complete).toBe(true);
		if (assessment.complete) {
			expect([...assessment.visibleDesktopIds]).toEqual(["desktop-main"]);
		}
	});

	it("validates identities and never writes ephemeral leases into localStorage", () => {
		const setItemSpy = vi.spyOn(localStorage, "setItem");
		try {
			expect(
				writeDesktopVisibilityLease({
					schemaVersion: 1,
					windowLabel: "win-source-control",
					desktopId: "desktop-main",
					visible: true,
					updatedAtMs: 1,
				}),
			).toBe(false);
			expect(readDesktopVisibilityLease("win-source-control")).toBeUndefined();
			expect(parseDesktopVisibilityLease("{broken")).toBeUndefined();

			expect(
				writeDesktopVisibilityLease({
					schemaVersion: 1,
					windowLabel: "main",
					desktopId: "desktop-main",
					visible: true,
					updatedAtMs: 1,
				}),
			).toBe(true);
			expect(setItemSpy).not.toHaveBeenCalled();
		} finally {
			setItemSpy.mockRestore();
		}

		// Rejects non-integer timestamps and oversized mountedDesktopIds lists.
		expect(
			parseDesktopVisibilityLease(
				JSON.stringify({
					schemaVersion: 1,
					windowLabel: "main",
					desktopId: "desktop-main",
					visible: true,
					updatedAtMs: 12.5,
				}),
			),
		).toBeUndefined();
		expect(
			parseDesktopVisibilityLease(
				JSON.stringify({
					schemaVersion: 1,
					windowLabel: "main",
					desktopId: "desktop-main",
					visible: true,
					updatedAtMs: 1,
					mountedDesktopIds: Array.from({ length: 257 }, (_, i) => `d-${i}`),
				}),
			),
		).toBeUndefined();
	});

	it("discards out-of-order native sync snapshots and never resurrects a locally removed lease", async () => {
		setTauriMode(true);
		let resolveSlow!: (v: readonly unknown[]) => void;
		let resolveFast!: (v: readonly unknown[]) => void;
		ipc.listNative
			.mockImplementationOnce(
				() => new Promise((r) => { resolveSlow = r; }),
			)
			.mockImplementationOnce(
				() => new Promise((r) => { resolveFast = r; }),
			);

		const slow = syncDesktopVisibilityLeasesFromNative();
		const fast = syncDesktopVisibilityLeasesFromNative();
		resolveFast([
			{
				schemaVersion: 1,
				windowLabel: "win-popout-1",
				desktopId: "desk-new",
				visible: true,
				updatedAtMs: 2_000,
			},
		]);
		await fast;
		expect(readDesktopVisibilityLease("win-popout-1")?.desktopId).toBe(
			"desk-new",
		);

		resolveSlow([
			{
				schemaVersion: 1,
				windowLabel: "win-popout-1",
				desktopId: "desk-stale",
				visible: true,
				updatedAtMs: 1_000,
			},
		]);
		await slow;
		expect(readDesktopVisibilityLease("win-popout-1")?.desktopId).toBe(
			"desk-new",
		);

		// When an older sync resolves BEFORE a newer overlapping sync finishes,
		// awaiting the older sync waits for the newer snapshot instead of returning
		// early with stale cache.
		let resolveFirst!: (v: readonly unknown[]) => void;
		let resolveSecond!: (v: readonly unknown[]) => void;
		ipc.listNative
			.mockImplementationOnce(
				() => new Promise((r) => { resolveFirst = r; }),
			)
			.mockImplementationOnce(
				() => new Promise((r) => { resolveSecond = r; }),
			);
		let firstSettled = false;
		const first = syncDesktopVisibilityLeasesFromNative().then((ok) => {
			firstSettled = true;
			return ok;
		});
		const second = syncDesktopVisibilityLeasesFromNative();
		resolveFirst([
			{
				schemaVersion: 1,
				windowLabel: "win-popout-1",
				desktopId: "desk-old-overlap",
				visible: true,
				updatedAtMs: 2_500,
			},
		]);
		await Promise.resolve();
		await Promise.resolve();
		expect(firstSettled).toBe(false);
		resolveSecond([
			{
				schemaVersion: 1,
				windowLabel: "win-popout-1",
				desktopId: "desk-latest-overlap",
				visible: true,
				updatedAtMs: 2_800,
			},
		]);
		expect(await first).toBe(true);
		expect(await second).toBe(true);
		expect(readDesktopVisibilityLease("win-popout-1")?.desktopId).toBe(
			"desk-latest-overlap",
		);

		// While our own remove IPC is still in flight, a native snapshot still
		// carrying "main" must not resurrect it.
		let finishRemove!: () => void;
		ipc.removeNative.mockImplementationOnce(
			() => new Promise<void>((r) => { finishRemove = r; }),
		);
		writeDesktopVisibilityLease({
			schemaVersion: 1,
			windowLabel: "main",
			desktopId: "desk-main",
			visible: true,
			updatedAtMs: 3_000,
		});
		removeDesktopVisibilityLease("main");
		await vi.waitFor(() => expect(ipc.removeNative).toHaveBeenCalledTimes(1));
		ipc.listNative.mockResolvedValueOnce([
			{
				schemaVersion: 1,
				windowLabel: "main",
				desktopId: "desk-main",
				visible: true,
				updatedAtMs: 3_000,
			},
		]);
		await syncDesktopVisibilityLeasesFromNative();
		expect(readDesktopVisibilityLease("main")).toBeUndefined();
		finishRemove();
	});

	it("fails closed on native sync error and guards removeNative to own window", async () => {
		setTauriMode(true);
		ipc.label = "main";
		writeDesktopVisibilityLease({
			schemaVersion: 1,
			windowLabel: "main",
			desktopId: "desk-main",
			visible: true,
			updatedAtMs: 5_000,
		});
		ipc.listNative.mockResolvedValueOnce([
			{
				schemaVersion: 1,
				windowLabel: "win-popout-2",
				desktopId: "desk-peer",
				visible: true,
				updatedAtMs: 5_000,
			},
		]);
		await syncDesktopVisibilityLeasesFromNative();
		expect(readDesktopVisibilityLease("win-popout-2")?.desktopId).toBe(
			"desk-peer",
		);

		// Removing another window's label locally must never clear our own native lease.
		removeDesktopVisibilityLease("win-popout-2");
		await Promise.resolve();
		expect(ipc.removeNative).not.toHaveBeenCalled();

		// Re-populate peer, then simulate native IPC error -> drops remote lease, keeps own.
		ipc.listNative.mockResolvedValueOnce([
			{
				schemaVersion: 1,
				windowLabel: "win-popout-2",
				desktopId: "desk-peer",
				visible: true,
				updatedAtMs: 5_100,
			},
		]);
		await syncDesktopVisibilityLeasesFromNative();
		ipc.listNative.mockRejectedValueOnce(new Error("ipc down"));
		await syncDesktopVisibilityLeasesFromNative();
		expect(readDesktopVisibilityLease("win-popout-2")).toBeUndefined();
		expect(readDesktopVisibilityLease("main")?.desktopId).toBe("desk-main");
	});

	it("proactively refreshes foreign leases before TTL, drops stalled peers, and recovers after wake", async () => {
		vi.useFakeTimers();
		vi.setSystemTime(new Date("2026-12-29T00:00:00.000Z"));
		setTauriMode(true);

		let notifyNativeChanged: (() => void) | undefined;
		ipc.listenNative.mockImplementation(async (listener) => {
			notifyNativeChanged = listener;
			return () => {
				if (notifyNativeChanged === listener) notifyNativeChanged = undefined;
			};
		});

		let peerUpdatedAt = Date.now();
		let peerHealthy = true;
		ipc.listNative.mockImplementation(async () => [
			{
				schemaVersion: 1,
				windowLabel: "win-popout-1",
				desktopId: "desk-popout",
				visible: true,
				mountedDesktopIds: ["desk-extra"],
				updatedAtMs: peerHealthy ? Date.now() : peerUpdatedAt,
			},
		]);

		const { result } = renderHook(() => useSpacesOtherWindowsMount("main"));
		await act(async () => {
			await Promise.resolve();
		});
		expect(result.current).toEqual(["desk-extra", "desk-popout"]);

		// Advance in 500ms steps across >2x TTL (16 seconds) without any native
		// changed event: healthy peer must never momentarily drop.
		for (let i = 0; i < 32; i += 1) {
			await act(async () => {
				await vi.advanceTimersByTimeAsync(500);
			});
			expect(result.current).toEqual(["desk-extra", "desk-popout"]);
		}

		// Once peer stalls (timestamp stops advancing), it drops promptly after TTL.
		peerUpdatedAt = Date.now();
		peerHealthy = false;
		await act(async () => {
			await vi.advanceTimersByTimeAsync(DESKTOP_VISIBILITY_LEASE_TTL_MS + 100);
		});
		expect(result.current).toEqual([]);

		// When the peer wakes up and native emits a stale-recovery change event,
		// the Space re-appears immediately even though presentation fields match.
		peerHealthy = true;
		await act(async () => {
			notifyNativeChanged?.();
			await Promise.resolve();
		});
		expect(result.current).toEqual(["desk-extra", "desk-popout"]);

		// A transient native IPC error fails closed, then retries automatically
		// without needing a presentation change event.
		ipc.listNative.mockRejectedValueOnce(new Error("transient ipc error"));
		await act(async () => {
			await vi.advanceTimersByTimeAsync(DESKTOP_VISIBILITY_LEASE_TTL_MS);
		});
		expect(result.current).toEqual([]);
		await act(async () => {
			await vi.advanceTimersByTimeAsync(2_100);
		});
		expect(result.current).toEqual(["desk-extra", "desk-popout"]);
	});
});

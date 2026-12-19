// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/lib/ipc", () => ({ appCompatibility: vi.fn() }));
const bridge = vi.hoisted(() => ({
  emitTo: vi.fn(async () => {}),
  handlers: new Map<string, () => void>(),
}));
vi.mock("@tauri-apps/api/event", () => ({ emitTo: bridge.emitTo }));
vi.mock("@/lib/platform/tauriBridge", () => ({
  listenWhenReady: vi.fn(async (event: string, handler: () => void) => {
    bridge.handlers.set(event, handler);
    return () => bridge.handlers.delete(event);
  }),
}));

import { appCompatibility } from "@/lib/ipc";
import { resetFrameBudgetSchedulerForTest } from "@/lib/scheduling/frameBudgetScheduler";
import {
  recheckBackends,
  startBackendCompatibilityWatch,
  useBackendCompatibilityStore,
} from "@/lib/platform/backendCompatibilityStore";
import type { ObservedBackend } from "@/lib/platform/backendReleaseWatch";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { noteKeyLost, useRemovedHostsStore } from "@/lib/settings/removedHosts";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";

function compat(mode: string, backendBuild: string | null, packageVersion?: string) {
  return {
    mode,
    comparisonBasis: "runtime-fingerprint",
    frontendBuildId: "0.1.1+front",
    frontendSourceRevision: null,
    frontendWorktreeOverlay: "unknown",
    frontendRuntimeFingerprint: `git-object-v1:${"a".repeat(40)}`,
    backend: backendBuild
      ? {
          buildId: backendBuild,
          packageVersion,
          runtimeFingerprint: `git-object-v1:${"a".repeat(40)}`,
        }
      : null,
    missingFeatures: [],
  };
}

beforeEach(() => {
  vi.useFakeTimers();
  resetFrameBudgetSchedulerForTest();
  useBackendCompatibilityStore.setState({
    compatibility: null,
    backends: [],
    localBackend: null,
  });
});

afterEach(() => {
  vi.useRealTimers();
  vi.clearAllMocks();
});

describe("backend compatibility watch", () => {
  it("probes immediately and publishes the mode", async () => {
    vi.mocked(appCompatibility).mockResolvedValue(compat("current", "0.1.1+front") as never);
    const stop = startBackendCompatibilityWatch();
    await vi.advanceTimersByTimeAsync(0);
    expect(useBackendCompatibilityStore.getState().compatibility?.mode).toBe("current");
    expect(document.documentElement.dataset.backendCompatibility).toBe("current");
    expect(document.documentElement.dataset.backendCompatibilityBasis).toBe(
      "runtime-fingerprint",
    );
    stop();
  });

  it("detects skew that develops after boot (재시작 없는 dev의 실제 시나리오)", async () => {
    vi.mocked(appCompatibility).mockResolvedValue(compat("current", "0.1.1+front") as never);
    const stop = startBackendCompatibilityWatch(60_000);
    await vi.advanceTimersByTimeAsync(0);
    expect(useBackendCompatibilityStore.getState().compatibility?.mode).toBe("current");

    // 이후 프론트가 리로드된 상황 — 다음 주기에서 skew로 전환돼야 한다
    vi.mocked(appCompatibility).mockResolvedValue(compat("version-skew", "0.1.1+old") as never);
    // 틱 발화 + maintenance 레인 슬라이스(폴백 시계 250ms 이내) 경과.
    await vi.advanceTimersByTimeAsync(60_000 + 300);
    expect(useBackendCompatibilityStore.getState().compatibility?.mode).toBe("version-skew");
    stop();
  });

  it("checks the backends at once when asked, and not after cleanup", async () => {
    vi.mocked(appCompatibility).mockResolvedValue(compat("current", "b", "0.2.121") as never);
    const observe = vi.fn(async (): Promise<readonly ObservedBackend[]> => []);
    const stop = startBackendCompatibilityWatch(60_000, observe);
    await vi.advanceTimersByTimeAsync(0);
    expect(observe).toHaveBeenCalledTimes(1);
    expect(observe).toHaveBeenLastCalledWith(false);
    recheckBackends();
    await vi.advanceTimersByTimeAsync(0);
    expect(observe).toHaveBeenCalledTimes(2);
    // Anew: a cached answer is what the caller doubts.
    expect(observe).toHaveBeenLastCalledWith(true);
    stop();
    recheckBackends();
    await vi.advanceTimersByTimeAsync(0);
    expect(observe).toHaveBeenCalledTimes(2);
  });

  it("asks the main window's watch from another window", async () => {
    recheckBackends();
    expect(bridge.emitTo).toHaveBeenCalledWith(
      { kind: "WebviewWindow", label: "main" },
      "dure://backend/recheck",
    );

    vi.mocked(appCompatibility).mockResolvedValue(compat("current", "b", "0.2.121") as never);
    const observe = vi.fn(async (): Promise<readonly ObservedBackend[]> => []);
    const stop = startBackendCompatibilityWatch(60_000, observe);
    await vi.advanceTimersByTimeAsync(0);
    bridge.handlers.get("dure://backend/recheck")?.();
    await vi.advanceTimersByTimeAsync(0);
    expect(observe).toHaveBeenCalledTimes(2);
    stop();
    await vi.advanceTimersByTimeAsync(0);
    expect(bridge.handlers.has("dure://backend/recheck")).toBe(false);
  });

  it("ends the reason for a missing host key once the profile is seen pinning one again (#2498)", () => {
    const status = (profileId: string, kind: "notPinned" | "checking" | "unreachable") =>
      ({ profileId, remote: null, kind, ...(kind === "notPinned" && { hostId: null }) }) as BackendStatus;
    const show = (...backends: BackendStatus[]) => {
      useBackendCompatibilityStore.setState({ backends });
      return useRemovedHostsStore.getState().keys;
    };
    show(status("a", "unreachable"), status("b", "unreachable"));
    noteKeyLost(["a", "b"], "Build box 2");
    // Read before the removal was seen: still about the key it had.
    expect(show(status("a", "checking"), status("b", "notPinned"))).toEqual({ a: "Build box 2", b: "Build box 2" });
    expect(show(status("a", "notPinned"), status("b", "unreachable"))).toEqual({ a: "Build box 2" });
    expect(show(status("a", "checking"))).toEqual({});
  });

  it("stops probing after cleanup", async () => {
    vi.mocked(appCompatibility).mockResolvedValue(compat("current", "b") as never);
    const stop = startBackendCompatibilityWatch(60_000);
    await vi.advanceTimersByTimeAsync(0);
    stop();
    const calls = vi.mocked(appCompatibility).mock.calls.length;
    await vi.advanceTimersByTimeAsync(180_000);
    expect(vi.mocked(appCompatibility).mock.calls.length).toBe(calls);
  });

  it("publishes how each configured backend stands against the app's release", async () => {
    vi.mocked(appCompatibility).mockResolvedValue(
      compat("current", "0.2.100+front", "0.2.100") as never,
    );
    const remote = { host: "build.example.test", port: 22, user: "dure" };
    const local: ObservedBackend = {
      profile: testDureBackendProfile("local", "local"),
      remote: null,
      observation: { state: "reported", version: "0.2.99" },
    };
    const observeBackends = vi.fn(async (): Promise<readonly ObservedBackend[]> => [
      local,
      {
        profile: testDureBackendProfile("build-vm", "ssh"),
        remote,
        observation: { state: "reported", version: "0.2.96" } as const,
      },
    ]);
    const stop = startBackendCompatibilityWatch(60_000, observeBackends);
    await vi.advanceTimersByTimeAsync(0);

    // Settings lists the SSH backends; this computer's own is kept apart.
    expect(useBackendCompatibilityStore.getState().backends).toEqual([
      { profileId: "build-vm", remote, kind: "behind", version: "0.2.96" },
    ]);
    expect(useBackendCompatibilityStore.getState().localBackend).toEqual({
      profileId: "local",
      remote: null,
      kind: "behind",
      version: "0.2.99",
    });

    // The backend was updated; the next pass reads it as current.
    observeBackends.mockResolvedValue([
      {
        profile: testDureBackendProfile("build-vm", "ssh"),
        remote,
        observation: { state: "reported", version: "0.2.100" } as const,
      },
    ]);
    await vi.advanceTimersByTimeAsync(60_000 + 300);
    expect(useBackendCompatibilityStore.getState().backends).toMatchObject([
      { profileId: "build-vm", kind: "current" },
    ]);
    stop();
  });

  it("keeps the last state when a probe fails", async () => {
    vi.mocked(appCompatibility).mockResolvedValue(compat("version-skew", "old") as never);
    const stop = startBackendCompatibilityWatch(60_000);
    await vi.advanceTimersByTimeAsync(0);
    vi.mocked(appCompatibility).mockRejectedValue(new Error("backend down"));
    await vi.advanceTimersByTimeAsync(60_000 + 300);
    expect(useBackendCompatibilityStore.getState().compatibility?.mode).toBe("version-skew");
    stop();
  });
});

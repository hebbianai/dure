import { emitTo } from "@tauri-apps/api/event";
import { create } from "zustand";
import { appCompatibility, type AppCompatibility } from "@/lib/ipc";
import { disposableListener } from "@/lib/platform/disposableListener";
import { listenWhenReady } from "@/lib/platform/tauriBridge";
import {
  type BackendReleaseCheck,
  createBackendReleaseTracker,
} from "@/lib/platform/backendReleaseWatch";
import { type BackendStatus, backendStatus } from "@/lib/platform/backendStatus";
import {
  clearMaintenanceLaneInterval,
  setMaintenanceLaneInterval,
} from "@/lib/scheduling/maintenanceLaneInterval";
import { forgetKeyLost } from "@/lib/settings/removedHosts";

/** 프론트↔백엔드 빌드 정합 상태 — 타이틀바 칩이 구독한다. */
interface BackendCompatibilityState {
  compatibility: AppCompatibility | null;
  /** How each configured SSH backend stands against this app (#1751), in
   *  catalog order. */
  backends: readonly BackendStatus[];
  /** How this computer's backend stands: Chat names it when it is older than
   *  this app (#1736). Null until it is read. */
  localBackend: BackendStatus | null;
}

export const useBackendCompatibilityStore = create<BackendCompatibilityState>(
  () => ({ compatibility: null, backends: [], localBackend: null }),
);

// A profile that pinned no host key does again, whoever pinned it: this window,
// another, the phone or the CLI. Why it had none is over.
useBackendCompatibilityStore.subscribe(({ backends }, before) => {
  if (backends === before.backends) return;
  const keyless = before.backends.filter(({ kind }) => kind === "notPinned");
  forgetKeyLost(
    backends
      .filter(
        ({ kind, profileId }) =>
          kind !== "notPinned" && keyless.some((status) => status.profileId === profileId),
      )
      .map(({ profileId }) => profileId),
  );
});

/** How often the watch makes a pass while the window is visible. */
export const BACKEND_WATCH_INTERVAL_MS = 60_000;

/** Another window asks the main window's watch for a pass with this. */
const RECHECK_EVENT = "dure://backend/recheck";

/** The running watch's pass, so an update can ask for one at once. */
let probeNow: (() => void) | undefined;

/** Asks every backend anew now, whatever it answered before. The watch runs in the main window, so another
 *  window asks it to, and hears the outcome through the main-window mirror. */
export function recheckBackends(): void {
  if (probeNow) probeNow();
  else
    void emitTo({ kind: "WebviewWindow", label: "main" }, RECHECK_EVENT).catch(
      () => {},
    );
}

/** 정합 상태 주기 감시. 트렁크가 빠른 dev에서는 프론트만 vite로 리로드되고
 *  Rust 백엔드는 옛 빌드로 남아 skew가 "나중에" 생긴다 — 부팅 시 1회 검사로는
 *  못 잡는다 (2026-07-28 connection error 사건, bd 5hc). 60초 간격 + 창 복귀
 *  시 재확인하고, 경고 로그는 모드가 바뀔 때만 남긴다.
 *  The same pass reads how each configured SSH backend stands; the tracker
 *  decides when a backend is asked again. */
export function startBackendCompatibilityWatch(
  intervalMs = BACKEND_WATCH_INTERVAL_MS,
  observeBackends?: BackendReleaseCheck,
): () => void {
  let disposed = false;
  let lastMode: string | undefined;
  // A backend pinned again by itself, or refused, is read as it stands then.
  const observe =
    observeBackends ??
    createBackendReleaseTracker(undefined, () => {
      if (!disposed) void probe();
    });

  const probe = async (anew = false) => {
    try {
      const compatibility = await appCompatibility(true);
      if (disposed) return;
      useBackendCompatibilityStore.setState({ compatibility });
      document.documentElement.dataset.backendCompatibility = compatibility.mode;
      document.documentElement.dataset.frontendBuild = compatibility.frontendBuildId;
      document.documentElement.dataset.backendBuild =
        compatibility.backend?.buildId ?? "legacy";
      document.documentElement.dataset.backendCompatibilityBasis =
        compatibility.comparisonBasis;
      document.documentElement.dataset.frontendRuntimeFingerprint =
        compatibility.frontendRuntimeFingerprint ?? "unavailable";
      document.documentElement.dataset.backendRuntimeFingerprint =
        compatibility.backend?.runtimeFingerprint ?? "unavailable";
      if (compatibility.mode !== lastMode) {
        lastMode = compatibility.mode;
        if (compatibility.mode !== "current") {
          console.warn("[backend compatibility]", compatibility);
        }
      }
      const appVersion = compatibility.backend?.packageVersion;
      if (!appVersion) return;
      const observed = await observe(anew);
      const statusOf = (kind: "local" | "ssh") =>
        observed
          .filter(({ profile }) => profile.kind === kind)
          .map((backend) => backendStatus(backend, appVersion));
      if (!disposed)
        useBackendCompatibilityStore.setState({
          backends: statusOf("ssh"),
          localBackend: statusOf("local")[0] ?? null,
        });
    } catch {
      /* 백엔드 무응답 — 다음 주기에 재시도 */
    }
  };

  void probe();
  const ownProbe = () => void probe(true);
  probeNow = ownProbe;
  const stopRecheck = disposableListener(listenWhenReady(RECHECK_EVENT, ownProbe));
  const timer = setMaintenanceLaneInterval(
    () => {
      if (document.visibilityState !== "hidden") void probe();
    },
    intervalMs,
    "backend-compatibility",
  );
  const onVisibility = () => {
    if (document.visibilityState === "visible") void probe();
  };
  document.addEventListener("visibilitychange", onVisibility);
  return () => {
    disposed = true;
    if (probeNow === ownProbe) probeNow = undefined;
    stopRecheck();
    clearMaintenanceLaneInterval(timer);
    document.removeEventListener("visibilitychange", onVisibility);
  };
}

import { t } from "@/lib/i18n";
import { clientStorage } from "@/lib/persistence/clientStorage";
import { followDurableStore } from "@/lib/persistence/followDurableStore";
import { recoverCurrentDurableStoreProjection } from "@/lib/persistence/currentDurableProjectionRecovery";
import {
  applyRehydratedAppStats,
  DURABLE_APP_STORE_NAME,
  useStore,
} from "@/store";
import {
  APP_STATS_STORE_NAME,
  rehydrateAppStatsFromDurableStorage,
} from "@/lib/settings/appStatsStorage";
import { useEffect } from "react";
import { create } from "zustand";
import { emitTo } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { setShellGlass, setTrafficLightDrop } from "@/lib/ipc";
import { visibleActiveDesktopId } from "@/lib/workspace/desktop/activeDesktop";
import { isMacPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import {
  SHELL_CORNER_RADIUS,
  TRAFFIC_LIGHT_CENTER,
  loadShellCornerRadius,
} from "@/lib/workspace/window/windowShellShape";
import { subscribeCurrentWindowFocus } from "@/lib/workspace/window/currentWindowFocus";
import { followHiddenFilePanesOfOtherWindows } from "@/lib/workspace/pane/hiddenFilePanesStore";
import { followHiddenPanesOfOtherWindows } from "@/lib/workspace/pane/hiddenPanesStore";
import { followPaneTitleOverridesOfOtherWindows } from "@/lib/workspace/pane/paneTitleOverrideStore";
import { subscribeCurrentWindowResize } from "@/lib/workspace/window/currentWindowResize";
import { WebviewKeyboardFocusRecovery } from "@/lib/workspace/window/webviewKeyboardFocusRecovery";
import { listenWhenReady } from "@/lib/platform/tauriBridge";
import { settleWithin } from "@/lib/scheduling/settleWithin";
import { MANAGED_AGENT_REHOSTED_EVENT } from "@/lib/sessions/managed/managedAgentRehostSyncContract";
import {
	followedSessionWindowAgent,
	followedSessionWindowLabel,
	forgetFollowedSessionWindow,
	normalizeAgentSessionSourceWindowLabel,
	normalizeAgentSessionSourcePaneOwnerId,
	publishAgentSessionSource,
	rememberAgentSessionSource,
	settleFollowedSessionWindows,
	subscribeAgentSessionRuntimeState,
} from "@/lib/workspace/window/agentSessionWindowSource";
import { backendStatusWindowMirror } from "@/lib/platform/backendStatusWindowMirror";
import { shareLaunchPresentations } from "@/lib/agents/launchPresentationSharing";
import { agentRuntimeWindowMirror } from "@/lib/workspace/window/agentRuntimeWindowMirror";
import { paneRecoveryWindowMirror } from "@/lib/workspace/window/paneRecoveryWindowMirror";
import { subscribeAgentSessionWindowCommands } from "@/lib/workspace/window/agentSessionWindowCommand";
import { executeAgentSessionWindowCommand } from "@/lib/workspace/window/agentSessionWindowCommandRuntime";
import {
	lookupSecondaryWindow,
	pollForWindow,
	revealSecondaryWindow,
	SECONDARY_WINDOW_LOOKUP_TIMEOUT_MS,
	SECONDARY_WINDOW_OPEN_TIMEOUT_MS,
	secondaryWindowOpening,
} from "@/lib/workspace/window/secondaryWindowOperation";
import { LEGACY_PRODUCT_COMPATIBILITY } from "@/lib/platform/legacyProductCompatibility";
import {
	type NativeSecondaryWindowRole,
	openNativeDesktopWindow,
	openNativeSecondaryWindow,
} from "@/lib/ipc/core";
import { keepOnTopWindowOptions } from "@/lib/workspace/window/windowKeepOnTop";
import { savedWindowFrameOptions } from "@/lib/workspace/window/windowSavedFrameRuntime";
import {
	agentSessionWindowLabel,
	popoutWindowLabel,
	secondaryWindowLabel,
} from "@/lib/workspace/window/windowLabel";
import { currentWindowRole } from "@/lib/workspace/window/windowRole";
import {
	LOADING_WINDOW_WAIT_MS,
	waitForMountedWorkspaceWindow,
} from "@/lib/workspace/window/mountedWorkspaceWindow";
import {
	onSpaceWindowRequest,
	SPACE_WINDOW_ACTION_EVENT,
	type SpaceWindowAction,
} from "@/lib/workspace/window/spaceWindow";
import type { Space } from "@/types";

export {
	FILE_PRESENTATION_WINDOW_LABEL,
	SECONDARY_WINDOW_LABEL_PREFIX,
} from "@/lib/workspace/window/windowLabel";
export {
	DURABLE_STORE_REHYDRATED_EVENT,
	rehydrateDurableStore,
} from "@/lib/persistence/durableStoreRehydration";

const LAST_MAIN_DESKTOP_KEY = "dure:last-main-desktop";

/** The Desktop a full desktop window (?desktop) opened on; null elsewhere. */
export function initialDesktopId(): string | null {
	const role = currentWindowRole();
	return role.kind === "desktop" ? role.desktopId : null;
}

/** The Desktop a pane popout window (?popout) shows; null elsewhere. */
export function initialPopoutDesktopId(): string | null {
	const role = currentWindowRole();
	return role.kind === "popout" ? role.desktopId : null;
}

/** 메인 창에서 마지막으로 보고 있던 데스크탑. 구조 상태와 분리해 저장하므로
 *  보조 창의 독립적인 activeSpaceId와 서로 덮어쓰지 않는다. */
export function rememberedMainDesktopId(): string | null {
  try {
    return (
      clientStorage.getItem(LAST_MAIN_DESKTOP_KEY) ??
      clientStorage.getItem(LEGACY_PRODUCT_COMPATIBILITY.mainDesktopStorageKey)
    );
  } catch {
    return null;
  }
}

export function rememberMainDesktopId(desktopId: string): void {
  if (!desktopId) return;
  try {
    clientStorage.setItem(LAST_MAIN_DESKTOP_KEY, desktopId);
  } catch {
    /* clientStorage unavailable — keep the runtime selection only */
  }
}

/** The Space this window opens on: the one its address names or, in the main
 *  window, the one it last showed, displayed as any active Space is
 *  (`visibleActiveDesktopId`): when this window can show it, otherwise the
 *  first Space it can show. */
export function openingSpaceId(
	spaces: readonly Pick<Space, "id" | "kind">[],
): string | undefined {
	return visibleActiveDesktopId(
		spaces,
		initialDesktopId() ?? rememberedMainDesktopId() ?? undefined,
	);
}

/** Whether this is the main window, where backend services run once. The
 *  app's alerts follow it too while it is open (alertingWindow.ts). Every
 *  other window names its role in its URL. */
export function isMainWindow(): boolean {
	return currentWindowRole().kind === "main";
}

/** Whether this is a full workspace window: main, or one a Desktop tab was
 *  torn out into. */
export function isFullWindow(): boolean {
	const { kind } = currentWindowRole();
	return kind === "main" || kind === "desktop";
}

/**
 * Keep native glass options aligned with the main window configuration.
 * Standard windowEffects let macOS clip blur, corners and shadow together;
 * shaping a transparent window did not clip its separate blur/shadow layers.
 * Match SHELL_CORNER_RADIUS so native material and CSS cannot leave wedges;
 * useNativeShellGlass later moves both to shellCornerRadius.
 * Choose material from observed transparency in both appearances, not its name;
 * the sidebar material previously obscured the backdrop in dark appearance.
 */
/**
 * 전체화면 여부에 따른 창의 네이티브 모서리 반경.
 *
 * CSS 반경만 떼면 전체화면에서도 모서리가 둥글게 남는다 — 셸을 깎는 건
 * `shellChromeClass`의 CSS와 창 유리(NSVisualEffectView)의 `cornerRadius`
 * 둘인데, 후자는 창을 만들 때 정해진 값을 그대로 들고 있기 때문이다. 화면을
 * 꽉 채운 창에서 그 반경만큼 네 모서리가 파여 뒤가 비쳤다(사용자 보고,
 * 2026-08-01).
 */
export function nativeShellRadius(
  fullscreen: boolean,
  cornerRadius = SHELL_CORNER_RADIUS,
): number {
  return fullscreen ? 0 : cornerRadius;
}

/**
 * 위 값을 실제 창에 건다. 전체화면 상태를 아는 곳(App 루트)에서 한 번 부른다.
 *
 * material의 밝기(dark)도 같이 보낸다. 창 NSAppearance를 앱 테마에 맞춰도
 * (windowAppearance.ts) 이 뷰까지 전파되지 않는 경우가 있어서다 — 어긋나면
 * 다크 UI 뒤에 라이트 material이 깔려 사이드바가 통째로 밝게 씻긴다
 * (2026-08-02 실측: 다크에서 셸 유리가 rgb(148)).
 *
 * `setEffects`를 다시 부르는 방법은 쓸 수 없다. window-vibrancy는 호출할 때마다
 * **새** effect 뷰를 만들어 붙이기만 하고 기존 뷰를 지우지 않으며, 새 뷰를
 * `Below`로 넣어서 반경이 남은 옛 뷰가 위에 그대로 남는다. Tauri의
 * `clearEffects`도 macOS 분기가 없어(`#[cfg(windows)]`뿐) 아무 일도 하지 않는다.
 * 그래서 이미 붙어 있는 그 뷰의 반경만 네이티브에서 직접 바꾼다
 * (src-tauri `shell_corner.rs`).
 */
export function useNativeShellGlass(fullscreen: boolean, dark: boolean): void {
  useEffect(() => {
    let disposed = false;
    // 실패해도 앱은 정상 동작한다 — 모서리·외형만 예전 값으로 남는다.
    loadShellCornerRadius()
      .then((radius) => {
        if (disposed) return;
        return setShellGlass(nativeShellRadius(fullscreen, radius), dark);
      })
      .catch((error) => {
        console.warn("[glass] failed to match the shell glass to app state", error);
      });
    return () => {
      disposed = true;
    };
  }, [fullscreen, dark]);
}

/**
 * 네이티브 신호등을 chrome 줄 중앙으로 내린다. macOS에서만 의미가 있다.
 *
 * 한 번 걸고 끝나지 않는다 — 신호등을 담은 NSTitlebarContainerView의 프레임을
 * 조정하는 방식이라 macOS가 리사이즈·전체화면 전환에서 되돌린다. 그래서 그
 * 시점마다 다시 건다. 백엔드는 이미 원하는 높이면 아무 일도 하지 않으므로
 * 반복 호출이 레이아웃을 흔들지 않는다.
 *
 * 전체화면에서는 macOS가 신호등을 감추고 버튼이 컨테이너에서 떨어져 나가
 * 백엔드가 조용히 넘어간다 — 복귀하면 이 효과가 다시 걸어 준다.
 */
export function useNativeTrafficLightDrop(fullscreen: boolean): void {
  const setMeasuredRight = useTrafficLightMetrics((state) => state.setRight);
  useEffect(() => {
    if (!isMacPlatform()) return;
    let disposed = false;
    const apply = () => {
      if (disposed) return;
      // 실패해도 앱은 정상 동작한다 — 신호등이 기본 위치에 남고 워드마크는
      // 폴백 여백을 쓴다.
      setTrafficLightDrop(TRAFFIC_LIGHT_CENTER, TRAFFIC_LIGHT_CENTER)
        .then((right) => {
          if (!disposed) setMeasuredRight(right ?? null);
        })
        .catch((error) => {
          console.warn("[chrome] failed to reposition the traffic lights", error);
        });
    };
    apply();
    // 리사이즈 중에는 macOS가 매 프레임 되돌리므로 이벤트마다 다시 건다.
    const stopResize = subscribeCurrentWindowResize(apply);
    return () => {
      disposed = true;
      stopResize();
    };
  }, [fullscreen, setMeasuredRight]);
}

/**
 * 네이티브에서 실측한 신호등 오른쪽 끝. 워드마크를 그 뒤 일정 간격에 붙이는 데
 * 쓴다 — 버튼 지름·간격은 macOS가 정하고 버전마다 흔들려 상수로는 못 맞춘다.
 * 실측 전(또는 macOS가 아닐 때)은 null이고 호출부가 폴백을 쓴다.
 */
export const useTrafficLightMetrics = create<{
  right: number | null;
  setRight: (right: number | null) => void;
}>((set) => ({
  right: null,
  setRight: (right) => set((state) => (state.right === right ? state : { right })),
}));

/** 앱의 전체 창을 하나 더 연다(VSCode "새 창"). 같은 UI·같은 데스크탑 목록을
 *  공유하되, 이 창은 지정된 데스크탑을 활성으로 시작한다. 각 창의 활성
 *  데스크탑은 독립적이라 모니터별로 다른 데스크탑을 볼 수 있다.
 *  The native app opens it with the main window's options and mints its
 *  label, so no page chooses a full window's label (src-tauri full_window.rs). */
export async function openDesktopWindow(desktopId: string) {
  const d = useStore.getState().spaces.find((x) => x.id === desktopId);
  try {
    await openNativeDesktopWindow(desktopId, d ? `Dure — ${d.name}` : "Dure");
  } catch (e) {
    console.error("Failed to open a new window:", e);
  }
}

/** 한 에이전트의 Diff Review만 담은 단독 창을 연다. 사이드바·데스크탑 탭 등
 *  IDE chrome 없이 diff pane만 전체 화면으로 띄운다 — 코드 리뷰를 별도
 *  모니터에 띄워두고 에이전트 pane과 나란히 보기 위한 표면(사용자 요청).
 *  desktop 창과 마찬가지로 label은 "win-" 접두사(capabilities glob)와 overlay
 *  타이틀바를 쓴다. 같은 에이전트로 다시 열면 기존 창을 포커스한다. */
const openingSecondaryWindows = new Set<string>();
/** How long a window whose creation was given up on can still appear. */
const LATE_WINDOW_MS = 10_000;

/** Return native and WebView focus to the originating surface before exit. */
export async function restoreWindowAfterSecondaryClose(windowLabel = "main") {
  const { WebviewWindow } = await import("@tauri-apps/api/webviewWindow");
	const sourceWindow = await lookupSecondaryWindow(() =>
		WebviewWindow.getByLabel(
			normalizeAgentSessionSourceWindowLabel(windowLabel),
		),
	);
  if (!sourceWindow) return;
  await revealSecondaryWindow(sourceWindow);
}

/** What the shared flow did: revealed the existing window, created one, or
 *  left the label to an opening already in flight. */
type SecondaryWindowOpening = "revealed" | "created" | "busy";

interface SecondaryWindowConfig {
  role: NativeSecondaryWindowRole;
  title: string;
  /** Whether the window takes the keyboard, as one a person just opened does.
   *  With `false` a new window is created without it and is not shown again,
   *  since showing a window gives it the keyboard on macOS; one that is
   *  already there is left as it is. */
  focus?: boolean;
}

/** Shared open-or-focus flow for single-instance secondary windows
 *  (diff / popout / source control / presentation): ask the native app to
 *  atomically create the window by typed role or reveal its existing one.
 *  Rejects when the window can be neither revealed nor created. */
async function revealOrCreateSecondaryWindow({
  role,
  title,
  focus = true,
}: SecondaryWindowConfig): Promise<SecondaryWindowOpening> {
  const label = secondaryWindowLabel(role);
  if (openingSecondaryWindows.has(label)) return "busy";
  openingSecondaryWindows.add(label);
  const opening = secondaryWindowOpening();
  try {
    const saved = await settleWithin(
      savedWindowFrameOptions(label),
      SECONDARY_WINDOW_LOOKUP_TIMEOUT_MS,
      {},
    );
    const frame = Object.keys(saved).length > 0 ? saved : undefined;
    const { alwaysOnTop } = keepOnTopWindowOptions(label);
    const opened = await opening.create(() =>
      openNativeSecondaryWindow(role, title, {
        focus,
        alwaysOnTop,
        ...(frame ? { frame } : {}),
      }),
    );
    return opened.created ? "created" : "revealed";
  } finally {
    openingSecondaryWindows.delete(label);
  }
}

/** Button-driven openers log a failure instead of surfacing it. */
async function openOrFocusSecondaryWindow(
  config: SecondaryWindowConfig & {
    /** Console prefix for thrown failures. */
    failureLog: string;
  },
): Promise<boolean> {
  try {
    return (await revealOrCreateSecondaryWindow(config)) !== "busy";
  } catch (e) {
    console.error(config.failureLog, e);
    return false;
  }
}

export async function openAgentDiffWindow(agentId: string, title?: string) {
  await openOrFocusSecondaryWindow({
    role: { kind: "diff", agentId },
    title: title ? `Diff — ${title}` : "Diff",
    failureLog: "Failed to open the Diff window:",
  });
}

/**
 * 한 Agent의 Terminal(Hmux 세션) 또는 Chat을 pane 이동 없이 크게 보여주는 단독 창.
 * stable label을 써서 같은 Agent 버튼을 다시 누르면 새 observer를 더 만들지 않고
 * 기존 창을 복원·포커스한다. 실제 runtime identity는 새 창의 persisted store에서
 * agentId로 다시 해석하므로 URL에 터미널 내용이나 credential을 넣지 않는다.
 */
export async function openAgentSessionWindow(
	agentId: string,
	title?: string,
	sourcePaneOwnerId?: string,
	sourceWindowLabel = getCurrentWindow().label,
) {
  const ownLabel = agentSessionWindowLabel(agentId);
	const source = {
		windowLabel: normalizeAgentSessionSourceWindowLabel(
			sourceWindowLabel,
		),
		paneOwnerId: normalizeAgentSessionSourcePaneOwnerId(sourcePaneOwnerId),
	};
	rememberAgentSessionSource(agentId, source);
  if (openingSecondaryWindows.has(ownLabel)) return;
  openingSecondaryWindows.add(ownLabel);
  const opening = secondaryWindowOpening();
  try {
		await settleFollowedSessionWindows();
		// A large window that followed a conversation to this Agent keeps the
		// label it was opened with, which only the frontend tracks.
		const followedLabel = followedSessionWindowLabel(agentId);
		if (followedLabel && followedLabel !== ownLabel) {
			const { WebviewWindow } = await import("@tauri-apps/api/webviewWindow");
			const followed = await opening.lookup(() =>
				WebviewWindow.getByLabel(followedLabel),
			);
			if (followed) {
				void publishAgentSessionSource(
					followedLabel,
					agentId,
					source,
				).catch(() => {});
				await opening.reveal(followed);
				return;
			}
			await forgetFollowedSessionWindow(followedLabel);
		}
		// Clear a stale followed-agent record for `ownLabel` before Rust creates
		// a fresh window so the mounting page reads `agentId`, not the old target.
		if (followedSessionWindowAgent(ownLabel)) {
			const { WebviewWindow } = await import("@tauri-apps/api/webviewWindow");
			const existingOwn = await opening.lookup(() =>
				WebviewWindow.getByLabel(ownLabel),
			);
			if (!existingOwn) {
				await forgetFollowedSessionWindow(ownLabel);
			}
		}
		const { alwaysOnTop } = keepOnTopWindowOptions(ownLabel);
		const opened = await opening.create(() =>
			openNativeSecondaryWindow(
				{
					kind: "sessionWindow",
					agentId,
					sourceWindow: source.windowLabel,
					...(source.paneOwnerId ? { sourcePane: source.paneOwnerId } : {}),
				},
				title ? `Dure — ${title}` : "Dure",
				{ focus: true, alwaysOnTop },
			),
		);
		if (opened.created && followedSessionWindowAgent(opened.label)) {
			await forgetFollowedSessionWindow(opened.label);
		}
		if (!opened.created) {
			void publishAgentSessionSource(
				opened.label,
				agentId,
				source,
			).catch(() => {});
		}
  } catch (e) {
    console.error("Failed to open the session window:", e);
  } finally {
    openingSecondaryWindows.delete(ownLabel);
  }
}

/** The light window of a popout Space: it renders that Space's panes without
 *  the sidebar or the Space bar, as the diff and source control windows do.
 *  Its label is stable, so opening the same popout again brings the window
 *  that is there forward. `focus: false` opens it without the keyboard, for a
 *  window the person did not just ask for. */
export async function openPopoutWindow(
  desktopId: string,
  title?: string,
  { focus }: { focus?: boolean } = {},
) {
  return openOrFocusSecondaryWindow({
    role: { kind: "popout", desktopId },
    title: title || "Dure",
    focus,
    failureLog: "Failed to open the popout window:",
  });
}

/** Brings the window of a popout Space forward, or opens it when it is not
 *  there. An opening of it that is already under way, such as the one that
 *  brings it back without the keyboard when the app starts, is waited for;
 *  that window then comes forward too. */
async function goToPopoutWindow(spaceId: string, name: string) {
	if (await openPopoutWindow(spaceId, name)) return;
	const late = await popoutWindowOpenedElsewhere(
		popoutWindowLabel(spaceId),
		LATE_WINDOW_MS,
	);
	if (late) await revealSecondaryWindow(late, SECONDARY_WINDOW_OPEN_TIMEOUT_MS);
}

/** The window of a popout Space that an opening already under way brings,
 *  once it is there; nothing when it is not within `waitMs`. */
async function popoutWindowOpenedElsewhere(label: string, waitMs: number) {
	const { WebviewWindow } = await import("@tauri-apps/api/webviewWindow");
	return pollForWindow(
		() => WebviewWindow.getByLabel(label).catch(() => null),
		waitMs,
		200,
	);
}

/** Opens the window of a popout Space for what is to happen there without a
 *  person having gone to it, such as a CLI call: the window gets no keyboard,
 *  and one that is there is left as it is. Answers its label once it shows
 *  the Space. Answers nothing for a Space with no window of its own, and when
 *  the window does not show the Space within `waitMs`; it goes on opening. */
export async function openPopoutWindowQuietly(
	spaceId: string,
	waitMs: number,
): Promise<string | undefined> {
	const space = useStore.getState().spaces.find(({ id }) => id === spaceId);
	if (space?.kind !== "popout") return undefined;
	const deadline = Date.now() + waitMs;
	const left = () => Math.max(1, deadline - Date.now());
	try {
		const label = popoutWindowLabel(space.id);
		const opened = await settleWithin(
			openPopoutWindow(space.id, space.name, { focus: false }),
			waitMs,
			"late" as const,
		);
		if (opened === "late") return undefined;
		// It was not opened here. Another opening of it may be under way, such
		// as a second call's: the window that one brings is the one to wait for.
		if (!opened && !(await popoutWindowOpenedElsewhere(label, left())))
			return undefined;
		await waitForMountedWorkspaceWindow(space.id, label, left());
		return label;
	} catch (error) {
		console.error(`[popout window:${spaceId}] not ready for a request`, error);
		return undefined;
	}
}

/** Tells the window of a popout Space what to do there. A window hears
 *  nothing while its page loads, so this waits until it shows the Space. */
async function sendSpaceWindowAction(spaceId: string, action: SpaceWindowAction) {
	const label = popoutWindowLabel(spaceId);
	await waitForMountedWorkspaceWindow(spaceId, label, LOADING_WINDOW_WAIT_MS);
	await emitTo({ kind: "WebviewWindow", label }, SPACE_WINDOW_ACTION_EVENT, {
		spaceId,
		action,
	});
}

/** Takes a person to the window of a popout Space that they went to from
 *  this window (`requestSpaceWindow`): it comes forward, or opens when it is
 *  not there, and takes the keyboard. What they started there, it then does. */
export function startSpaceWindowRequests(): () => void {
	return onSpaceWindowRequest(({ spaceId, action }) => {
		const space = useStore.getState().spaces.find(({ id }) => id === spaceId);
		if (space?.kind !== "popout") return;
		void goToPopoutWindow(space.id, space.name)
			.then(() => action && sendSpaceWindowAction(space.id, action))
			.catch((error) =>
				console.error("Failed to reach the popout window:", error),
			);
	});
}

/** Closes the window of a popout Space once it is there. A failed move looks
 *  for it for ten seconds: a lookup can fail or take seconds on a busy machine,
 *  and a window whose creation was given up on can still appear. */
export async function closePopoutWindow(desktopId: string) {
  const { WebviewWindow } = await import("@tauri-apps/api/webviewWindow");
  const label = popoutWindowLabel(desktopId);
  const opened = await pollForWindow(
    () => WebviewWindow.getByLabel(label).catch(() => null),
    LATE_WINDOW_MS,
    500,
  );
  await opened?.close();
}

/** 소스 제어 별도 창 — 사이드바 패널의 미러(단일 창, 이미 있으면 포커스).
 *  DiffWindow와 같은 bare-root 문법(?panel=source-control). */
export async function openSourceControlWindow() {
  await openOrFocusSecondaryWindow({
    role: { kind: "sourceControl" },
    title: t("common.sourceControl"),
    failureLog: "Failed to open the source control window:",
  });
}

/** The one window an agent presents a file in (?panel=presentation). A new
 *  window covers most of the display this window is on (computed in Rust);
 *  presenting again reveals and focuses the same window at the size the person
 *  left it. Rejects when the window can be neither revealed nor created. */
export async function openFilePresentationWindow(
  title: string,
): Promise<"revealed" | "created"> {
  const opening = await revealOrCreateSecondaryWindow({
    role: { kind: "presentation" },
    title,
  });
  if (opening === "busy") throw new Error("The presentation window is already opening");
  return opening;
}

/** macOS(WKWebView) — 런타임에 만든 창은 WKWebView가 first responder가 되지
 *  않아 키보드 입력이 창 전체에서 하나도 들어오지 않는다(창 안을 클릭해도
 *  복구되지 않음). Window.setFocus()는 makeKeyAndOrderFront만 하므로 웹뷰
 *  레벨 포커스를 명시적으로 요청한다(=makeFirstResponder). 단, 첫 클릭이 이미
 *  xterm textarea에 DOM 포커스를 준 뒤 늦게 도착한 native focus 이벤트에서 이를
 *  다시 호출하면 그 textarea를 덮어써 두 번째 클릭이 필요해진다. 호출 시작과
 *  동적 import 완료 뒤 모두 document focus를 확인해, 웹뷰가 아직 focus를 받지
 *  못한 경우에만 복구한다. */
export function startWebviewKeyboardFocus(): () => void {
  const recovery = new WebviewKeyboardFocusRecovery({
    hasDomFocus: () => document.hasFocus(),
    loadTarget: async () => {
      const { getCurrentWebview } = await import("@tauri-apps/api/webview");
      return getCurrentWebview();
    },
    // Reuse the WebView-wide native authority already consumed by terminals;
    // one extra Tauri listener per focus concern only creates ordering races.
    subscribeNativeFocus: async (listener) =>
      subscribeCurrentWindowFocus(listener),
  });
  recovery.start();
  return () => recovery.dispose();
}

/** Everything only the main window knows and any window may show. */
const MAIN_WINDOW_MIRRORS = [
	agentRuntimeWindowMirror,
	paneRecoveryWindowMirror,
	backendStatusWindowMirror,
];

/** Re-read authoritative durable state after another WebView commits it,
 * and hold what only the main window knows in every other window.
 * activeSpaceId remains window-local because it is not persisted. */
export function startWindowSync() {
  const stopAgentSessionCommands = subscribeAgentSessionWindowCommands(
    executeAgentSessionWindowCommand,
  );
  const stopRuntimeState = subscribeAgentSessionRuntimeState(
    (sessionId, state) =>
      useStore.getState().setSessionAgentRuntimeState(sessionId, state),
  );
  const mirrorSide = isMainWindow() ? "publish" : "follow";
  const stopMirrors = MAIN_WINDOW_MIRRORS.map((mirror) => mirror[mirrorSide]());
  const stopLaunchSettings = shareLaunchPresentations();
  const appStore = followDurableStore(DURABLE_APP_STORE_NAME, async () => {
    await recoverCurrentDurableStoreProjection();
  });
  const statsStore = followDurableStore(APP_STATS_STORE_NAME, async () => {
    await rehydrateAppStatsFromDurableStorage(applyRehydratedAppStats);
  });
  // Every window hides panes, brings them back, and renames pane titles.
  const stopHiddenPanes = [
    followHiddenPanesOfOtherWindows(),
    followHiddenFilePanesOfOtherWindows(),
    followPaneTitleOverridesOfOtherWindows(),
  ];
  // A delayed receipt may describe a superseded Host. Reuse the durable read;
  // its post-commit invalidation also covers hints delivered before persistence.
  const stopManagedRehost = listenWhenReady(
    MANAGED_AGENT_REHOSTED_EVENT,
    () => appStore.request(),
  ).catch((error) => {
    console.warn("[window-sync] managed rehost subscription failed", error);
    return () => {};
  });
  return () => {
    appStore.stop();
    statsStore.stop();
    for (const stopHidden of stopHiddenPanes) stopHidden();
    stopAgentSessionCommands();
    stopRuntimeState();
    for (const stopMirror of stopMirrors) stopMirror();
    stopLaunchSettings();
    void stopManagedRehost.then((stop) => stop());
  };
}

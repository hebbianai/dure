import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  DockviewReact,
  themeAbyss,
  type DockviewReadyEvent,
  type IDockviewPanel,
  type IDockviewPanelProps,
} from "dockview-react";
import { ChatDraftMoveNotice } from "@/components/workspace/ChatDraftMoveNotice";
import { PaneChrome } from "@/components/workspace/PaneChrome";
import { DesktopWatermark } from "@/components/workspace/DesktopWatermark";
import { PaneLauncher } from "@/components/workspace/PaneLauncher";
import { syncOnboardingPaneHeaders } from "@/lib/onboarding/onboardingPaneHeader";
import { WorkspaceRuntimeProvider } from "@/components/workspace/WorkspaceRuntimeContext";
import {
  INACTIVE_DESKTOP_MOUNT_SETTLE_MS,
  inactiveDesktopSkipsRendering,
} from "@/lib/workspace/desktop/inactiveDesktopPresentation";
import { AgentPanel } from "@/components/panels/AgentPanel";
import { TerminalPanel } from "@/components/panels/TerminalPanel";
import { SshPanel } from "@/components/panels/SshPanel";
import {
  LazyBrowserPanelLoader,
  LazyMobileSimulatorPanelLoader,
  LazyDiffPanelLoader,
  LazyFileViewerPanelLoader,
  LazyGitPanelLoader,
  LazyGitHubIssuePanelLoader,
  LazyGitHubWorkspacePanelLoader,
  LazyMockupPanelLoader,
  LazyOnboardingPanelLoader,
  LazyTokenInspectorPanelLoader,
} from "@/components/workspace/LazyWorkspacePanels";
import { openDesktopInitialTerminal } from "@/lib/workspace/dock/terminalOpen";
import { getDragState } from "@/lib/workspace/pane/paneDragState";
import { applyPendingPanelFocus } from "@/lib/workspace/dock/panelFocusHandoff";
import {
  isDockviewProjectionOnly,
  registerDockview,
  unregisterDockview,
} from "@/lib/workspace/dock/dockRegistry";
import { installInteriorBoundaryDrop } from "@/lib/workspace/pane/paneInsertionDrop";
import {
  installPaneCardCorners,
  type PaneCardCornersHandle,
} from "@/lib/workspace/pane/paneCardCorners";
import { installPaneDragSource } from "@/lib/workspace/pane/paneDragSource";
import { installPaneGroupDropRules } from "@/lib/workspace/pane/paneGroupDropRules";
import { installPaneRemovalCleanup } from "@/lib/workspace/pane/paneRemovalCleanup";
import { installPaneWindowDropTarget } from "@/lib/workspace/pane/paneWindowTransferRuntime";
import { handleSidebarDrop } from "@/lib/sidebar/sidebarDropHandler";
import { installPaneDragBehaviors } from "@/lib/workspace/pane/paneDragBehaviors";
import { recordPaneFocus } from "@/lib/workspace/window/windowPlaceNavigation";
import { DEFAULT_UI_PREFS, useStore } from "@/store";
import { t } from "@/lib/i18n";
import { DOCKVIEW_DROP_TUNING } from "@/lib/workspace/dock/dockviewDropTuning";
import { observeDockviewContainer } from "@/lib/workspace/dock/dockviewContainerResize";
import {
  rehydrateDurableStore,
  subscribeDurableStoreLayoutProjection,
} from "@/lib/persistence/durableStoreRehydration";
import { recoverCurrentDurableProjection } from "@/lib/persistence/currentDurableProjectionRecovery";
import {
  onLayoutPush,
  publishLayoutPush,
  projectPushedLayout,
} from "@/lib/workspace/layout/layoutPushChannel";
import { installWorkspaceLayoutPersistence } from "@/lib/workspace/layout/workspaceLayoutPersistence";
import { WorkspaceLayoutProjection } from "@/lib/workspace/layout/workspaceLayoutProjection";
import { dockPanelReference } from "@/lib/workspace/dock/dockPanelParameters";
import { installPaneFocusProbe } from "@/lib/workspace/performance/paneFocusProbe";
import { workspacePerformance } from "@/lib/workspace/performance/workspacePerformance";
import { schedulePostPaint } from "@/lib/scheduling/postPaint";
import { markWindowContentPainted } from "@/lib/workspace/boot/windowBootState";
import { browserMessageTasks } from "@/lib/scheduling/messageTask";
import { LatestScheduledValue } from "@/lib/scheduling/latestScheduledValue";
import { focusContextForPane, type FocusContext } from "@/lib/workspace/focusContext";
import { shouldCreateDefaultInitialTerminalFromState, shouldOpenPendingInitialTerminal } from "@/lib/workspace/workspaceInitialTerminal";
import {
  isTerminalPresentationPanel,
  terminalPresentationSetReady,
  TerminalPresentationRoleStore,
} from "@/lib/terminal/presentation/terminalPresentationRoleStore";
import { activateOnPointerDown } from "./WorkspacePaneContent";
export { activateOnPointerDown } from "./WorkspacePaneContent";

// 분할된 창 사이 간격 — 시안 2070:32418은 spacing/0-5(2px)로 가른다. 선 하나가
// 아니라 뒤 sheet 표면이 2px 드러나는 방식이라, pane마다 테두리를 그리지 않아도
// 경계가 읽힌다. 이제 설정(외관 > 분할 패널 > 구분선 두께)이 이 값을 정하고,
// 기본값은 그 시안 값 그대로다. 테마 객체는 값이 실제로 바뀔 때만 새로
// 만든다 — 매 렌더 새 객체를 넘기면 dockview가 테마를 다시 적용한다.
const DEFAULT_PANE_THEME = { ...themeAbyss, gap: DEFAULT_UI_PREFS.splitterSize };

const components = {
  launcher: activateOnPointerDown(PaneLauncher),
  agent: activateOnPointerDown(AgentPanel),
  terminal: activateOnPointerDown(TerminalPanel),
  ssh: activateOnPointerDown(SshPanel),
  fileviewer: activateOnPointerDown(LazyFileViewerPanelLoader),
  browser: activateOnPointerDown(LazyBrowserPanelLoader),
  mobileSimulator: activateOnPointerDown(LazyMobileSimulatorPanelLoader),
  git: activateOnPointerDown(LazyGitPanelLoader),
  github: activateOnPointerDown(LazyGitHubWorkspacePanelLoader),
  githubissue: activateOnPointerDown(LazyGitHubIssuePanelLoader),
  diff: activateOnPointerDown(LazyDiffPanelLoader),
  mockup: activateOnPointerDown(LazyMockupPanelLoader),
  tokeninspector: activateOnPointerDown(LazyTokenInspectorPanelLoader),
  onboarding: activateOnPointerDown(LazyOnboardingPanelLoader),
};

function deriveFocusCtx(panel: IDockviewPanel | undefined): FocusContext | null {
  return focusContextForPane(
    panel ? dockPanelReference(panel) : undefined,
    useStore.getState(),
    t("common.terminal"),
  );
}

/** Hmux creation is asynchronous. Its eventual pane addition commits the
 * current Dockview and layout together; saving the still-empty layout first
 * could race that addition and remove the pane, so it is only marked shown. */
function openInitialTerminal(
  desktopId: string,
  api: DockviewReadyEvent["api"],
  layoutProjection: WorkspaceLayoutProjection,
) {
  openDesktopInitialTerminal(desktopId, api);
  layoutProjection.markShown(api);
}

export const Workspace = memo(function Workspace({
  desktopId,
  active,
  frozen = false,
}: {
  desktopId: string;
  active: boolean;
  /** Mounted-but-frozen shell tier: hidden, no paint, non-terminal state preserved. */
  frozen?: boolean;
}) {
  // 외관 > 분할 패널. 저장된 프리퍼런스에 아직 이 필드가 없을 수 있어(구버전
  // persist) 기본값으로 메운다.
  const splitterSize = useStore(
    (state) => state.uiPrefs.splitterSize ?? DEFAULT_UI_PREFS.splitterSize,
  );
  const paneTheme = useMemo(
    () =>
      splitterSize === DEFAULT_PANE_THEME.gap
        ? DEFAULT_PANE_THEME
        : { ...themeAbyss, gap: splitterSize },
    [splitterSize],
  );
  // Gate for content-visibility on an inactive shell; the conditions and
  // their reasons live in inactiveDesktopPresentation.
  const [mountSettled, setMountSettled] = useState(false);
  useEffect(() => {
    const timer = setTimeout(
      () => setMountSettled(true),
      INACTIVE_DESKTOP_MOUNT_SETTLE_MS,
    );
    return () => clearTimeout(timer);
  }, []);
  const dockviewApi = useRef<DockviewReadyEvent["api"]>(undefined);
  const workspaceElement = useRef<HTMLDivElement>(null);
  const dockviewElement = useRef<HTMLDivElement>(null);
  const initialTerminalPending = useRef(false);
  const workspaceDisposing = useRef(false);
  const activeRef = useRef(active);
  const layoutProjectionRef = useRef<WorkspaceLayoutProjection | null>(null);
  layoutProjectionRef.current ??= new WorkspaceLayoutProjection(() =>
    useStore.getState(),
  );
  const layoutProjection = layoutProjectionRef.current;
  const cardCorners = useRef<PaneCardCornersHandle | undefined>(undefined);
  const presentationRoleStoreRef =
    useRef<TerminalPresentationRoleStore | null>(null);
  presentationRoleStoreRef.current ??= new TerminalPresentationRoleStore();
  const presentationRoleStore = presentationRoleStoreRef.current;
  const foregroundPanelIdRef = useRef<string | null | undefined>(undefined);
  activeRef.current = active;
  const focusContextPublisherRef = useRef<LatestScheduledValue<FocusContext | null>>(null);
  focusContextPublisherRef.current ??= new LatestScheduledValue<FocusContext | null>({
    schedule: (publish) => {
      const tasks = browserMessageTasks();
      const handle = tasks.request(publish);
      return () => tasks.cancel(handle);
    },
    publish: (focusContext) => {
      if (!activeRef.current || workspaceDisposing.current) return;
      useStore.getState().setFocusCtx(focusContext);
    },
  });
  const focusContextPublisher = focusContextPublisherRef.current;

  const publishActiveFocusContext = useCallback(() => {
    if (!activeRef.current || workspaceDisposing.current) return;
    const panel = dockviewApi.current?.activePanel;
    const context = deriveFocusCtx(panel);
    if (context || panel?.api.component === "agent") {
      focusContextPublisher.request(context);
    } else {
      focusContextPublisher.cancel();
    }
  }, [focusContextPublisher]);

  useEffect(() => {
    const api = dockviewApi.current;
    if (!api) return;
    let parameters: { dispose(): void } | undefined;
    const observeActivePane = () => {
      parameters?.dispose();
      parameters = api.activePanel?.api.onDidParametersChange(publishActiveFocusContext);
      publishActiveFocusContext();
    };
    const selection = api.onDidActivePanelChange(observeActivePane);
    observeActivePane();
    return () => {
      parameters?.dispose();
      selection.dispose();
    };
  }, [desktopId, publishActiveFocusContext]);

  const updateForegroundPanel = useCallback(
    (panel: IDockviewPanel | undefined) => {
      const panelId =
        panel && isTerminalPresentationPanel(panel) ? panel.id : null;
      foregroundPanelIdRef.current = panelId;
      presentationRoleStore.configure({
        active: activeRef.current,
        foregroundPanelId: panelId,
      });
    },
    [presentationRoleStore],
  );

  // A projection's replay is not an edit.
  const editableApi = useCallback(
    () =>
      workspaceDisposing.current || layoutProjection.projecting
        ? undefined
        : dockviewApi.current,
    [layoutProjection],
  );

  // Only the active Space of the focused window saves whatever its layout becomes.
  const layoutWriter = useCallback(
    () => (activeRef.current && document.hasFocus() ? editableApi() : undefined),
    [editableApi],
  );

  const commitLayout = useCallback(() => {
    const api = layoutWriter();
    return api ? layoutProjection.persist(api, desktopId) : false;
  }, [desktopId, layoutProjection, layoutWriter]);

  // A pane says it changed itself, so this saves behind another view too. The
  // window in front takes that over only when it is told.
  const commitPaneChange = useCallback(() => {
    const api = editableApi();
    if (!api || !layoutProjection.persist(api, desktopId)) return false;
    if (!layoutWriter()) publishLayoutPush([desktopId]);
    return true;
  }, [desktopId, editableApi, layoutProjection, layoutWriter]);

  const captureResizeLayoutCommit = useCallback(() => {
    const api = layoutWriter();
    return api ? () => layoutProjection.persist(api, desktopId) : undefined;
  }, [desktopId, layoutProjection, layoutWriter]);

  useLayoutEffect(() => {
    workspaceDisposing.current = false;
    return () => {
      // Set this before Dockview's passive cleanup can emit panel/layout events.
      workspaceDisposing.current = true;
    };
  }, [desktopId]);

  useLayoutEffect(() => {
    if (!active) focusContextPublisher.cancel();
    const panel = dockviewApi.current?.activePanel ?? undefined;
    if (panel) {
      updateForegroundPanel(panel);
      return;
    }
    presentationRoleStore.configure({
      active,
      foregroundPanelId: foregroundPanelIdRef.current,
    });
  }, [
    active,
    focusContextPublisher,
    presentationRoleStore,
    updateForegroundPanel,
  ]);

  useEffect(() => {
    // Dockview can survive a React refresh while Workspace effects reconnect.
    // Keep every external binding with its cleanup; onReady only runs when
    // Dockview is created and must not replay saved layout or session creation.
    const api = dockviewApi.current;
    if (!api) return;
    // Initial terminal creation needs registration in onReady. Renew that same
    // registration here after an effect cleanup without recreating the pane.
    registerDockview(desktopId, api);
    const stopContainerResize = dockviewElement.current
      ? observeDockviewContainer(dockviewElement.current, api)
      : undefined;
    const container = workspaceElement.current;
    const stopBoundaryDrop = container
      ? installInteriorBoundaryDrop({
        api,
        container,
        dropNewPane: (nativeEvent, group) => handleSidebarDrop({ nativeEvent, group, position: "center" }, desktopId, workspaceElement.current),
        draggedPanelId: () => {
          const drag = getDragState();
          return drag && drag.fromDesktopId === desktopId ? drag.panelId : null;
        },
      })
      : undefined;

    // Only groups touching the card's outer edge receive rounded corners.
    const corners = container
      ? installPaneCardCorners({
        container,
        onLayoutChange: (listener) => api.onDidLayoutChange(listener),
      })
      : undefined;
    cardCorners.current = corners;

    const stopDragBehaviors = installPaneDragBehaviors(
      api,
      () => workspaceElement.current,
    );
    const stopLayoutPersistence = installWorkspaceLayoutPersistence({
      document,
      onLayoutChange: (listener) => api.onDidLayoutChange(listener),
      onWillMutateLayout: (listener) => api.onWillMutateLayout(listener),
      onDidMutateLayout: (listener) => api.onDidMutateLayout(listener),
      commitOrdinary: () => {
        if (!isDockviewProjectionOnly(api)) commitLayout();
      },
      captureResizeCommit: captureResizeLayoutCommit,
    });

    const applyExternalLayout = (): boolean => {
      // The writer already has the authoritative live Dockview. Reconcile
      // background copies before they can later overwrite it with stale data.
      // Focus filtering for ordinary storage events and forced correlated
      // commands is owned by subscribeDurableStoreLayoutProjection.
      const outcome = layoutProjection.project(api, desktopId, {
        live: true,
        fallback: "report",
      });
      if (outcome === "projected") initialTerminalPending.current = false;
      return outcome !== "failed";
    };
    const stopDurableProjection = subscribeDurableStoreLayoutProjection(
      desktopId,
      applyExternalLayout,
    );
    // 크로스-창 pane 이동의 명시적 push — storage 이벤트가 rehydrate보다
    // 먼저 오므로 여기서 직접 재수화한 뒤 강제 반영한다.
    const stopLayoutPush = onLayoutPush((notice) => {
      if (!notice.desktopIds.includes(desktopId)) return;
      void projectPushedLayout(
        rehydrateDurableStore,
        applyExternalLayout,
        recoverCurrentDurableProjection,
      );
    });
    const unmountPerformance = workspacePerformance.mountWorkspace(desktopId);
    return () => {
      layoutProjection.settle();
      stopContainerResize?.();
      stopLayoutPersistence();
      stopDurableProjection();
      stopLayoutPush();
      stopBoundaryDrop?.();
      corners?.dispose();
      cardCorners.current = undefined;
      stopDragBehaviors();
      unregisterDockview(desktopId, api);
      // StrictMode replays effect cleanup without recreating component refs.
      presentationRoleStore.configure({
        active: false,
        foregroundPanelId: null,
      });
      focusContextPublisher.cancel();
      unmountPerformance();
    };
  }, [captureResizeLayoutCommit, commitLayout, desktopId, focusContextPublisher, layoutProjection, presentationRoleStore]);

  // Runs once per Dockview; its subscriptions end with that Dockview.
  const onReady = useMemo(
    () => ({ api }: DockviewReadyEvent) => {
      dockviewApi.current = api;
      registerDockview(desktopId, api);

      const restored = layoutProjection.project(api, desktopId, {
        live: false,
        fallback: "stored-then-empty",
      });
      if (restored === "empty") {
        // idle prewarm은 세션을 만들지 않는다. 첫 실행도 import 확인 전에는
        // 터미널 세션을 만들지 않는다.
        initialTerminalPending.current = !activeRef.current;
        if (
          activeRef.current &&
          shouldCreateDefaultInitialTerminalFromState(useStore.getState())
        ) {
          openInitialTerminal(desktopId, api, layoutProjection);
        }
      }

      installPaneGroupDropRules(api);

      // Same-slot content replacement emits a layout change, not add/remove.
      // Project the current content into the group-owned header in either case.
      const syncGuideHeaders = () => syncOnboardingPaneHeaders(api.groups);
      syncGuideHeaders();
      api.onDidLayoutChange(syncGuideHeaders);

      // 다른 데스크탑에서 이 데스크탑의 스페이스를 클릭해 넘어온 경우, 레이아웃
      // 복원 후 그 패널을 전면으로 (그룹에 겹쳐 있어도 setActive로 앞으로).
      applyPendingPanelFocus(desktopId);

      // Selection history and presentation priority remain view-owned.
      installPaneFocusProbe(api, {
        desktopId,
        isActive: () => activeRef.current,
        isDisposing: () => workspaceDisposing.current,
        select: (panel) => {
          recordPaneFocus(api, panel?.id);
          updateForegroundPanel(panel);
        },
      });
      installPaneDragSource(api, { desktopId, saveLayout: commitLayout });
      installPaneRemovalCleanup(api, {
        desktopId,
        replacingPanes: () =>
          layoutProjection.projecting || workspaceDisposing.current,
      });
    },
    [
      commitLayout,
      desktopId,
      layoutProjection,
      updateForegroundPanel,
    ],
  );

  useEffect(
    () =>
      installPaneWindowDropTarget({
        desktopId,
        isActive: () => activeRef.current,
        api: () => dockviewApi.current,
        element: () => workspaceElement.current,
      }),
    [desktopId],
  );

  // 다른 데스크탑의 pane을 클릭해 넘어온 경우 그 pane을 앞으로 가져온다.
  // onReady는 최초 마운트에서만 오므로, warm으로 남아 있던 데스크탑에는 이
  // 경로가 유일하다 (lib/dock.ts applyPendingPanelFocus).
  useEffect(() => {
    if (!active) return;
    applyPendingPanelFocus(desktopId);
    // 숨은 데스크탑은 content-visibility로 자손 레이아웃이 없어 pane 모서리를
    // 측정할 수 없다. 그 사이 다른 창이 layout을 밀어넣었을 수 있고, 다시
    // 보이는 순간에는 layout 이벤트도 컨테이너 리사이즈도 오지 않는다 —
    // 여기서 한 번 다시 재어야 표시가 낡은 분할에 머물지 않는다.
    cardCorners.current?.refresh();
  }, [active, desktopId]);

  useEffect(() => {
    if (!active) return;
    const api = dockviewApi.current;
	if (initialTerminalPending.current && api) {
		initialTerminalPending.current = false;
		const state = useStore.getState();
		const createInitial = shouldCreateDefaultInitialTerminalFromState(state);
      // 백그라운드 mount 뒤 pane 이동이 먼저 커밋될 수 있다. 그 사이 채워진
      // live/persisted layout을 다시 확인해 기본 터미널 중복 생성을 막는다.
		if (
			createInitial && shouldOpenPendingInitialTerminal({
				livePanelCount: api.panels.length,
				persistedLayout: state.layouts[desktopId],
			})
      ) {
        openInitialTerminal(desktopId, api, layoutProjection);
		}
    }
    const panel = api?.activePanel;
    updateForegroundPanel(panel ?? undefined);
    publishActiveFocusContext();
  }, [
    active,
    desktopId,
    layoutProjection,
    publishActiveFocusContext,
    updateForegroundPanel,
  ]);

  useLayoutEffect(() => {
    if (!active) return;
    let readinessFrame: number | undefined;
    const readinessDeadline = performance.now() + 2_000;
    const sealWhenPanelsRegistered = () => {
      const api = dockviewApi.current;
      if (
        api &&
        terminalPresentationSetReady(
          api.panels,
          (panelIds) =>
            workspacePerformance.hasExpectedTerminalPanels(desktopId, panelIds),
          performance.now() >= readinessDeadline,
        )
      ) {
        workspacePerformance.sealVisibleTerminals(desktopId);
        return;
      }
      readinessFrame = requestAnimationFrame(sealWhenPanelsRegistered);
    };
    const firstFrame = requestAnimationFrame(() => {
      workspacePerformance.markWorkspaceFirstFrame(desktopId);
    });
    const cancelPaint = schedulePostPaint(window, () => {
      workspacePerformance.markWorkspacePaint(desktopId);
      // The same post-paint moment tells the boot splash it can leave.
      markWindowContentPainted();
      readinessFrame = requestAnimationFrame(sealWhenPanelsRegistered);
    });
    return () => {
      cancelAnimationFrame(firstFrame);
      cancelPaint();
      if (readinessFrame !== undefined) cancelAnimationFrame(readinessFrame);
    };
  }, [active, desktopId]);

  // 사이드바 드롭(파일/터미널/에이전트/SSH/Spaces 이동) — lib/sidebarDropHandler.
  const onDidDrop = useMemo(
    () => (event: { nativeEvent: DragEvent; position: string; group?: unknown }) =>
      handleSidebarDrop(event, desktopId, workspaceElement.current),
    [desktopId],
  );

  return (
    <WorkspaceRuntimeProvider
      desktopId={desktopId}
      active={active}
      frozen={frozen}
      presentationRoleStore={presentationRoleStore}
      commitLayout={commitPaneChange}
    >
      {/* Inactive workspaces move off-screen so Dockview and non-terminal pane
          state remain mounted. Warm shells also keep their structured terminal
          attachments (Hmux observer, replica, painted rows) so activation is a
          repaint rather than an attach round trip; TerminalView releases them
          only for the frozen tier. Frozen shells additionally use
          visibility:hidden. Once its mount settles every inactive shell
          uses content-visibility to leave style/layout/paint work; retained
          terminals never publish canonical geometry from that skipped state
          (StructuredTerminalView gates it on the active desktop) and blur their
          input on deactivation. Active always wins over the one-frame-later
          tier reconciliation. Engines without content-visibility keep frozen
          shells on visibility:hidden and warm shells laid out off-screen.

          contain: 마운트된 데스크탑들은 같은 부모의 형제라, 한 데스크탑 안의
          DOM 변경이 조상으로 전파되면 이어지는 치수 읽기가 다른 데스크탑까지
          전부 재레이아웃했다(2026-08-03 전환 중 sample: 레이아웃 1회
          100-470ms). strict 봉쇄로 dirty가 데스크탑 경계를 넘지 않는다.
          absolute inset-0라 size 봉쇄 안전, fixed 자손은 전부 portal 사용.

          pointer-events를 토글하지 않는 이유: 상속 속성이라 컨테이너에서
          바꾸면 떠나는 쪽·오는 쪽 두 서브트리 전체의 스타일이 무효화돼,
          전환 중 치수 읽기마다 130-180ms 재계산이 남았다
          (containment 이후에도 스타일 무효화는 봉쇄되지 않는다 — 2026-08-03
          sample). -200vw 이동만으로 좌표 기반 히트테스트가 이미 불가능하고,
          contain이 fixed 자손의 뷰포트 탈출도 막으므로 토글 없이 안전하다.
          키보드 포커스는 pointer-events와 무관하게 전환 로직이 옮긴다. */}
      <div
        ref={workspaceElement}
        id={`desktop-panel-${desktopId}`}
        // 시안 2070:32418 "Main Container": 워크스페이스 전체가 radius 12px의
        // 카드 한 장이고, 그 안에서 pane들이 2px 간격으로 나뉜다.
        //
        // 라운드와 그림자가 여기(dockview 바깥)에 붙는 게 핵심이다. pane마다
        // 그림자를 주려던 예전 시도는 dockview가 각 그룹을 overflow 걸린 래퍼에
        // 넣어 통째로 잘렸다. 바깥에 한 번 붙이면 잘릴 조상이 없고, 코너 pane의
        // 둥근 모서리도 이 클리핑이 알아서 만들어 준다 — 시안에서도 바깥 네
        // 모서리만 둥글고 안쪽은 각지다.
        // 라운드 값은 --glass-radius-pane 하나가 출처다 — pane 포커스 링의 바깥
        // 모서리(index.css의 data-pane-card-corners)가 이 클리핑과 정확히
        // 겹쳐야 잘리지 않는다.
        //
        // The outline is an inset ring inside the clipping boundary so the
        // active pane can replace it without producing a double border. The
        // 1px padding is both the card's edge and the focus ring's room: the
        // design specifies a 1px card outline (GLASS.md §3), and the ring is
        // one 1px layer that lands exactly in it, so a focused pane turns that
        // edge into the ring instead of adding a second line. It briefly ran at
        // 2.5px to fit a ring plus a gap-colour seam; the seam is now the card
        // edge itself, which is this padding. Card-corner group radii subtract
        // the same 1px to stay concentric (index.css).
        // 라이트에서는 이 패딩이 sheet 색이라 선으로 읽히지 않는다.
        className="pane-card-surface absolute inset-0 overflow-hidden rounded-[var(--glass-radius-pane)] p-px bg-transparent"
        style={{
          transform: active ? "none" : "translateX(-200vw)",
          visibility: frozen && !active ? "hidden" : undefined,
          contentVisibility: inactiveDesktopSkipsRendering({
            active,
            mountSettled,
          })
            ? "hidden"
            : undefined,
          contain: "strict",
          // Half of this is each group's seam shadow (index.css .dv-groupview).
          ["--pane-gap" as string]: `${splitterSize}px`,
        }}
        aria-hidden={!active}
        aria-labelledby={`desktop-tab-${desktopId}`}
        role="tabpanel"
      >
        <DockviewReact
          ref={dockviewElement}
          disableAutoResizing
          components={components as Record<string, React.FunctionComponent<IDockviewPanelProps>>}
          onReady={onReady}
          onDidDrop={onDidDrop as never}
          {...DOCKVIEW_DROP_TUNING}
          theme={paneTheme}
          singleTabMode="fullwidth"
          watermarkComponent={DesktopWatermark}
          defaultTabComponent={PaneChrome}
        />
        <ChatDraftMoveNotice desktopId={desktopId} />
      </div>
    </WorkspaceRuntimeProvider>
  );
});

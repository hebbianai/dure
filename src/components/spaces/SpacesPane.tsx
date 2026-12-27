import { useSurfaceCommit } from "@/components/common/usePageWork";
import {
  useCallback,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type DragEvent as ReactDragEvent,
} from "react";
import {
  prepareAgentRemoval,
  executeAgentRemoval,
} from "@/lib/agents/resourceLifecycle";
import { agentRemovalRegistrationIdentity } from "@/lib/agents/agentRemovalRegistration";
import { isAgentPaneMounted } from "@/lib/workspace/layout/agentPaneLocations";
import { dockviewRegistry } from "@/lib/workspace/dock/dockRegistry";
import { RotateCcw, Trash2 } from "lucide-react";
import {
  movePanelsToDesktop,
  openAgentPanelOnDesktop,
} from "@/lib/workspace/dock";
import { openTerminalOnDesktop } from "@/lib/workspace/dock/terminalOpen";
import { resumeAgentPanel } from "@/lib/sessions/launch/managedAgentFirstStart";
import { useLocationAdd } from "@/components/spaces/useLocationAdd";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { openAgentDiffWindow } from "@/lib/workspace/window/windows";
import { useUnopenedAgentVisibilityStore } from "@/lib/spaces/unopenedAgentVisibilityStore";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import {
  beginSpacesRowDrag,
  endSpacesRowDrag,
  type SpacesDragItem,
  writeSpacesPaneDragData,
} from "@/lib/spaces/spacesDrag";
import { setPaneDragImage } from "@/lib/workspace/pane/paneDragImage";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import {
  SectionHeaderRow,
  SidebarHairline,
} from "@/components/sidebar/SidebarItems";
import { IconButton } from "@/components/ui/icon-button";
import { SpacesAddLocationMenu } from "@/components/spaces/SpacesAddLocationMenu";
import { SpacesPaneHeader } from "@/components/spaces/SpacesPaneHeader";
import { SpacesEmptyState } from "@/components/spaces/SpacesEmptyState";
import { SpacesDesktopSection } from "@/components/spaces/SpacesDesktopSection";
import { SpacesOpenRowList } from "./SpacesOpenRowList";
import { restoreHiddenFilePaneOnDesktop } from "@/lib/files/fileViewerPane";
import { useHiddenFilePanes } from "@/lib/workspace/pane/hiddenFilePanesStore";
import {
  FOLD_REVEAL_CLASS,
  useFoldMotion,
} from "@/components/spaces/useFoldMotion";
import { SpacesUnopenedRepositoryGroup } from "@/components/spaces/SpacesUnopenedRepositoryGroup";
import { usePaneRows } from "./usePaneRows";
import { groupSpacePanes } from "@/lib/spaces/spacesHierarchy";
import { DesktopAddMenuButton } from "@/components/spaces/DesktopAddMenuButton";
import { WorktreeAgentDialog } from "@/components/agents/WorktreeAgentDialog";
import { LocationManagerDialog } from "@/components/spaces/LocationManagerDialog";
import { openAgentRemovalDialog } from "@/lib/agents/agentRemovalDialog";
import {
  useSpacesPaneState,
  useUnopenedAgentsState,
} from "@/components/spaces/useSpacesPaneState";
import type { Provider } from "@/types";
import { SidebarScrollArea } from "@/components/ui/scroll-area";
import { useSidebarScrollMemory } from "@/components/sidebar/useSidebarScrollMemory";
import { useDiffReviewCapabilities } from "@/components/scm/useDiffReviewCapabilities";
import { standaloneDiffSource } from "@/lib/scm/review/diffReviewCapability";
import type { PaneRow } from "./spacesRowTypes";
import { useRecentSessionHistory } from "@/components/sessions/useRecentSessionHistory";
import { useHiddenPanes } from "@/lib/workspace/pane/hiddenPanesStore";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import { useSpacesSelection } from "@/components/spaces/useSpacesSelection";
import { useSpacesCollapsedGroups } from "@/lib/spaces/spacesCollapsedGroupsStore";
import { normalizeSpacesQuery } from "@/lib/spaces/spacesSearch";
import { useSpacesPaneUi } from "@/lib/spaces/spacesPaneUiStore";
import { groupSpacesByRepository } from "@/lib/spaces/spaceRepositoryGroups";
import {
  UNOPENED_SECTION_FOLD_KEY,
  unopenedRepositoryRow,
} from "@/lib/spaces/unopenedAgentGroups";
import { indexUnopenedAgentConversations } from "@/lib/spaces/unopenedAgentPresentation";
import { spacesEmptyStateKind } from "@/lib/spaces/spacesEmptyState";
import { unopenedAgentRows } from "@/lib/spaces/unopenedAgentRows";

export function SpacesPane() {
  useSurfaceCommit("commit.agentList");
  const paneState = useSpacesPaneState();
  const {
    agents,
    desktops,
    projects,
    activeDesktopId,
    setActiveDesktop,
    sshHosts,
    readActiveDesktopId,
    readAgents,
  } = paneState;
  const recentSessionHistory = useRecentSessionHistory(sshHosts);
  const unopenedConversationIndex = useMemo(
    () => indexUnopenedAgentConversations(recentSessionHistory.entries),
    [recentSessionHistory.entries],
  );
  const spaces = usePaneRows(paneState);
  const standaloneDiffSources = useMemo(
    () =>
      spaces.flatMap((space) => {
        const source = standaloneDiffSource(space);
        return source ? [source] : [];
      }),
    [spaces],
  );
  const { capabilities: diffCapabilities, probe: probeDiffCapability } =
    useDiffReviewCapabilities(standaloneDiffSources);
  // 검색어는 탭 왕복에 살아남는 모듈 스토어 소유(spacesPaneUiStore).
  const query = useSpacesPaneUi((state) => state.query);
  const setQuery = useSpacesPaneUi((state) => state.setQuery);
  const [locationManagerOpen, setLocationManagerOpen] = useState(false);
  const { pickLocalFolder } = useLocationAdd();
  const requestAgentRemoval = useCallback((agent: (typeof agents)[number]) => {
    openAgentRemovalDialog(agent);
  }, []);
  // 워크트리 에이전트 생성 — 데스크탑 '+'에서 host(로컬/원격)·시작 위치와 함께 연다.
  const [worktreeAgentTarget, setWorktreeAgentTarget] = useState<{
    desktopId: string;
    host?: { id: string; name: string };
    initialPath?: string;
    initialProvider?: Provider;
  } | null>(null);
  const normalizedQuery = normalizeSpacesQuery(query);
  const openAgentIds = useMemo(
    () =>
      new Set(
        spaces.flatMap((space) =>
          space.kind === "agent" && space.agentId ? [space.agentId] : [],
        ),
      ),
    [spaces],
  );
  const hiddenPaneIds = useHiddenPanes((state) => state.hidden);
  const { candidates, activity, attention } = useUnopenedAgentsState(
    agents,
    openAgentIds,
    hiddenPaneIds,
  );
  const hiddenUnopenedAgents = useUnopenedAgentVisibilityStore(
    (state) => state.hidden,
  );
  // visible과 숨김 수를 한 파생으로 계산한다 — 감지 워크트리 섹션과 같은
  // 문법: 검색으로 걸러진 목록을 기준으로 "숨김 n"을 센다.
  const { visible: unopenedAgents, hiddenCount: unopenedHiddenCount } = useMemo(
    () =>
      unopenedAgentRows({
        candidates,
        projects,
        sshHosts,
        conversationIndex: unopenedConversationIndex,
        activity,
        ...attention,
        normalizedQuery,
        hidden: hiddenUnopenedAgents,
      }),
    [
      candidates,
      hiddenUnopenedAgents,
      projects,
      sshHosts,
      activity,
      attention,
      normalizedQuery,
      unopenedConversationIndex,
    ],
  );
  const clearingUnopenedRef = useRef(false);
  const [clearingUnopened, setClearingUnopened] = useState(false);
  const [clearUnopenedError, setClearUnopenedError] = useState("");
  const clearUnopenedAgents = async () => {
    if (clearingUnopenedRef.current) return;
    clearingUnopenedRef.current = true;
    setClearingUnopened(true);
    setClearUnopenedError("");
    const results = await Promise.allSettled(
      candidates.map(async (agent) => {
        if (isAgentPaneMounted(agent.id, dockviewRegistry)) return;
        const operation = await prepareAgentRemoval(agent.id, {
          deleteWorktree: false,
          expectedIdentity: agentRemovalRegistrationIdentity(agent),
        });
        if (isAgentPaneMounted(agent.id, dockviewRegistry)) return;
        await executeAgentRemoval(operation);
      }),
    );
    setClearUnopenedError(
      results
        .flatMap((result, index) =>
          result.status === "rejected"
            ? [
                `${agentDisplayName(candidates[index])}: ${result.reason instanceof Error ? result.reason.message : String(result.reason)}`,
              ]
            : [],
        )
        .join("\n"),
    );
    clearingUnopenedRef.current = false;
    setClearingUnopened(false);
  };
  const collapsed = useSpacesCollapsedGroups((state) => state.collapsed);
  const hierarchy = useMemo(
    () => groupSpacePanes(desktops, spaces, normalizedQuery, collapsed),
    [desktops, spaces, normalizedQuery, collapsed],
  );
  const unopenedGroups = useMemo(
    () => groupSpacesByRepository(unopenedAgents.map(unopenedRepositoryRow)),
    [unopenedAgents],
  );
  const unopenedFold = useFoldMotion(UNOPENED_SECTION_FOLD_KEY);
  const hasScrollableSpacesContent = hierarchy.groups.length > 0;
  const {
    selected,
    clearSelection,
    contextMenuKey,
    conversionBusyKeys,
    selectedPromotionSummary,
    closeConfirm,
    confirmClose,
    cancelCloseConfirm,
    onSpaceClick,
    onContextMenuOpenChange,
    menuHandlers,
    forkRegisteredAgent,
    resolveDragItems,
  } = useSpacesSelection({
    spaces,
    selectionOrder: hierarchy.selectionOrder,
    diffCapabilities,
    probeDiffCapability,
  });
  const onCloseConfirm = useCallback(() => void confirmClose(), [confirmClose]);

  // 핸들러 정체성 규약(useSpacesSelection과 동일): memo된 저장소 그룹이 행
  // 내용 변화 아닌 핸들러 재바인딩으로 깨지지 않게 정체성을 고정하고, 최신
  // 행 목록은 커밋 직후 갱신되는 ref로 읽는다.
  const rowsRef = useRef<readonly PaneRow[]>(spaces);
  // Searches never replace the saved position of the unfiltered list.
  const listRef = useRef<HTMLDivElement>(null);
  useSidebarScrollMemory(listRef, normalizedQuery ? null : "spaces", true);
  useLayoutEffect(() => {
    rowsRef.current = spaces;
  });

  // Restore hidden views through their original opener and anchor.
  const onSpaceRowClick = useCallback(
    (
      event: Parameters<typeof onSpaceClick>[0],
      key: string,
      desktopId: string,
    ) => {
      const space = rowsRef.current.find((candidate) => candidate.key === key);
      if (event.metaKey || event.ctrlKey || event.shiftKey) {
        onSpaceClick(event, key, desktopId);
        return;
      }
      if (space?.hidden) clearSelection();
      if (space?.hidden && space.component === "fileviewer") {
        const id = space.panelId ?? key;
        const record = useHiddenFilePanes.getState().hidden[id];
        if (record?.desktopId === desktopId)
          restoreHiddenFilePaneOnDesktop(desktopId, id, record);
        return;
      }
      if (space?.hidden && space.agentId) {
        const agentId = space.agentId;
        const agent = readAgents().find(
          (candidate) => candidate.id === agentId,
        );
        if (agent) {
          openAgentPanelOnDesktop(desktopId, agent);
          return;
        }
      }
      onSpaceClick(event, key, desktopId);
    },
    [onSpaceClick, readAgents, clearSelection],
  );
  // Resume also starts an Agent whose session was never created (#2098).
  const openUnopenedAgent = useCallback((agent: (typeof agents)[number]) => {
    clearSelection();
    void resumeAgentPanel(readActiveDesktopId(), agent);
  }, []);
  // 전용 워크트리 삭제 선택이 필요해 네이티브 confirm 대신 커스텀 다이얼로그.
  const killUnopenedAgent = requestAgentRemoval;
  // 지금 보이는 에피소드 시퀀스를 관측치로 기록한다 — 다음 에피소드가 행을
  // 자동으로 되살린다(unopenedAgentVisibility의 계약).
  const hideUnopenedAgent = useCallback((agent: (typeof agents)[number]) => {
    useUnopenedAgentVisibilityStore.getState().hide({
      id: agent.id,
      episode: useAgentAttention.getState().episodes[agent.id] ?? 0,
    });
  }, []);
  const viewUnopenedAgentDiff = useCallback(
    (agent: (typeof agents)[number]) => {
      // 열린 pane의 diff와 같은 동작 — 좌측 패널에서 여는 diff는 창이다.
      void openAgentDiffWindow(agent.id, agentDisplayName(agent));
    },
    [],
  );
  const forkUnopenedAgent = useCallback(
    (agent: (typeof agents)[number], provider: Provider) => {
      forkRegisteredAgent(agent.id, readActiveDesktopId(), provider);
    },
    [forkRegisteredAgent],
  );
  // 데스크탑 '+'의 agent 항목 — ⋮ "새 에이전트 시작"과 같은 다이얼로그.
  const onAddAgent = useCallback((desktopId: string) => {
    setWorktreeAgentTarget({ desktopId });
  }, []);
  const onAddTerminal = useCallback((desktopId: string) => {
    openTerminalOnDesktop(desktopId, { kind: "inherited" });
  }, []);

  // ── 행 드래그 → 데스크탑 헤더/패널 영역으로 pane 이동 ──
  const [dropTargetKey, setDropTargetKey] = useState<string | null>(null);
  const onRowDragStart = useCallback(
    (event: ReactDragEvent, key: string) => {
      const items = resolveDragItems(key);
      beginSpacesRowDrag(items);
      const draggedSpace = rowsRef.current.find((space) => space.key === key);
      setPaneDragImage(event.dataTransfer, {
        title: draggedSpace?.title ?? key,
        count: items.length,
      });
      // 한 pane은 Dockview pane drag와 동일한 MIME/현재 drag identity도 함께
      // 싣는다. 이 둘이 있어야 같은 데스크탑의 안쪽 경계 삽입과 다른 창의
      // target-first drop이 Spaces에서 시작해도 같은 경로를 탄다.
      writeSpacesPaneDragData(
        event.dataTransfer,
        items,
        getCurrentWindow().label,
      );
    },
    [resolveDragItems],
  );
  const onRowDragEnd = useCallback(() => {
    endSpacesRowDrag();
    setDropTargetKey(null);
  }, []);
  const onActivateDesktop = useCallback(
    (desktopId: string) => {
      clearSelection();
      setActiveDesktop(desktopId, "reveal");
    },
    [clearSelection, setActiveDesktop],
  );
  const onDragLeaveSection = useCallback((sectionKey: string) => {
    setDropTargetKey((prev) => (prev === sectionKey ? null : prev));
  }, []);
  const onDropOnDesktop = useCallback(
    (desktopId: string, droppedItems: readonly SpacesDragItem[]) => {
      setDropTargetKey(null);
      endSpacesRowDrag();
      const items = droppedItems.filter(
        (item) => item.fromDesktopId !== desktopId,
      );
      if (items.length === 0) return; // 같은 데스크탑 드롭 등 — 선택도 유지
      void movePanelsToDesktop(items, desktopId);
      clearSelection();
    },
    [clearSelection],
  );

  const activeDesktop = desktops.find(
    (desktop) => desktop.id === activeDesktopId,
  );
  const canCloseDesktop =
    desktops.filter((desktop) => desktop.kind !== "popout").length > 1;

  const rowBindings = {
    diffCapabilities,
    selected,
    contextMenuKey,
    conversionBusyKeys,
    selectedPromotionEligible: selectedPromotionSummary.eligible,
    selectedPromotionDeferred: selectedPromotionSummary.deferred,
    onSpaceClick: onSpaceRowClick,
    onContextMenuOpenChange,
    onRowDragStart,
    onRowDragEnd,
    menuHandlers,
    closeConfirm,
    onCloseConfirm,
    onCloseCancel: cancelCloseConfirm,
    selectedTerminals: selectedPromotionSummary.terminals,
  };
  const emptyKind =
    !unopenedAgents.length &&
    !unopenedHiddenCount &&
    (!hierarchy.groups.length ||
      (!normalizedQuery && !spaces.length && !projects.length))
      ? spacesEmptyStateKind({
          query: normalizedQuery,
          hasLocations: projects.length > 0,
        })
      : null;
  const emptyState = emptyKind && (
    <SpacesEmptyState
      kind={emptyKind}
      onAddFolder={() => void pickLocalFolder()}
      desktopId={activeDesktop?.id}
    />
  );
  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col pt-1.5">
      <SpacesPaneHeader
        query={query}
        onQueryChange={setQuery}
        actions={
          <>
            <SpacesAddLocationMenu
              onManageLocations={() => setLocationManagerOpen(true)}
            />
            {/* 항상 보이는 추가 메뉴 — 활성 데스크탑에 agent 또는 terminal을 연다.
                  그룹 헤더의 hover '+'와 같은 메뉴다(발견 가능성 보완). */}
            {activeDesktop && (
              <DesktopAddMenuButton
                desktop={activeDesktop}
                onAddAgent={onAddAgent}
                onAddTerminal={onAddTerminal}
                triggerClassName=""
              />
            )}
          </>
        }
      />
      <SidebarScrollArea
        ref={listRef}
        edgeFade
        className="min-h-0 flex-1"
        viewportClassName="pt-2 pb-3"
        data-spaces-list
      >
        {hierarchy.groups.map(
          ({ desktop, spaces: panes, attentionCount, programStatusCount }) => (
            <SpacesDesktopSection
              key={desktop.id}
              desktop={desktop}
              attentionCount={attentionCount}
              programStatusCount={programStatusCount}
              canClose={canCloseDesktop}
              isDropTarget={dropTargetKey === desktop.id}
              onActivate={onActivateDesktop}
              onAddAgent={onAddAgent}
              onAddTerminal={onAddTerminal}
              onDragEnterSection={setDropTargetKey}
              onDragLeaveSection={onDragLeaveSection}
              onDropOnDesktop={onDropOnDesktop}
            >
              <div className="@container/space-open-rows mx-2 mt-1.5">
                {panes.length === 0 ? (
                  <p className="px-2 py-1.5 text-meta text-muted-foreground">
                    {t("spaces.empty.noPanes")}
                  </p>
                ) : (
                  <SpacesOpenRowList spaces={panes} {...rowBindings} />
                )}
              </div>
            </SpacesDesktopSection>
          ),
        )}

        {(unopenedAgents.length > 0 ||
          unopenedHiddenCount > 0 ||
          clearingUnopened ||
          clearUnopenedError) && (
          <section
            ref={unopenedFold.sectionRef}
            aria-labelledby="unopened-agents-heading"
          >
            {/* A rule, not a gap: what is above are sessions that are open
                  and what follows are agents that are not — a change of kind,
                  which is what a rule marks (owner rule 2026-09-08). Still
                  nothing when there is nothing above: search can filter every
                  open space away, and a rule at the top of the scroll area
                  divides nothing. */}
            {hasScrollableSpacesContent && <SidebarHairline />}
            {/* 2391:43540 "Sidebar/Label" — 데스크탑 그룹 라벨과 같은 층의
                  제목이라 13px medium을 유지하고, 라벨도 같은 16px 열에 둔다:
                  접기 셰브런은 끝에 선다(앞에 서면 이 제목 하나만 열에서 밀려
                  난다 — 사용자 제보 2026-09-03). 카탈로그의 섹션 머리행: 라벨이
                  곧 접기 토글이고, 개수 뒤에 "숨김 n", 우측에 전체 복원
                  (RotateCcw). 개별 복원 대신 새 attention 에피소드가 행을 자동으로
                  되살린다. */}
            <SectionHeaderRow
              as="h3"
              id="unopened-agents-heading"
              // The marker Pinned takes at the other end of the tab, and the
              // one the Files tab uses: a 32px box, 11px medium at 70%, on
              // the rows' own 16px column (mx-2 over its px-2). It was 13px
              // in a 24px box — the size a repository name takes inside the
              // list below it, so the band's marker and the first row under
              // it read as one weight, and the tab's two bands wore two
              // faces (owner call 2026-09-14). Clear and the fold chevron
              // still sit in the taller box; the count went with the other
              // folded counts (owner call 2026-09-15).
              size="label"
              className="mx-2"
              weight="medium"
              chevron="trailing"
              label={t("spaces.pane.unopenedAgents")}
              expanded={!unopenedFold.collapsed}
              onToggle={unopenedFold.onToggle}
              // Terminate every unopened agent: a trash glyph that shows while
              // the marker is hovered, the way a repository row's rail does,
              // and keeps its slot so nothing shifts. It was a 13px "Clear"
              // text button, the loudest thing on the row and a click away
              // from a list you had not looked at; the glyph says what it
              // does — this ends the agents, it does not hide them — and the
              // long form stays as the tooltip. Hiding one agent moved into
              // the row's details card beside Resume (owner call 2026-09-14).
              actions={
                <>
                  <IconButton
                    title={t("spaces.pane.clearUnopened")}
                    className="invisible group-hover/label:visible group-focus-within/label:visible"
                    disabled={clearingUnopened || candidates.length === 0}
                    aria-busy={clearingUnopened}
                    onClick={() => void clearUnopenedAgents()}
                  >
                    <Trash2 />
                  </IconButton>
                  {unopenedHiddenCount > 0 && (
                    <IconButton
                      title={t("spaces.pane.restoreHiddenAgents")}
                      onClick={() =>
                        useUnopenedAgentVisibilityStore.getState().restoreAll()
                      }
                    >
                      <RotateCcw />
                    </IconButton>
                  )}
                </>
              }
            />
            {clearUnopenedError && (
              <p
                role="alert"
                className="mx-4 whitespace-pre-line text-xs text-destructive"
              >
                {clearUnopenedError}
              </p>
            )}
            {/* 열린 목록과 같은 저장소 접기 셸, 같은 12px 열 — 저장소마다 접히고
                  섹션 전체도 접힌다. 접힘 키는 섹션의 이름공간 아래라 열린 목록의
                  같은 저장소와 따로 논다. */}
            {!unopenedFold.collapsed && (
              <div
                className={cn(
                  "@container/space-open-rows mx-2",
                  FOLD_REVEAL_CLASS,
                )}
              >
                {unopenedGroups.map((group) => (
                  <SpacesUnopenedRepositoryGroup
                    key={group.key}
                    group={group}
                    sectionHeadingId="unopened-agents-heading"
                    projects={projects}
                    sshHosts={sshHosts}
                    onOpen={openUnopenedAgent}
                    onViewDiff={viewUnopenedAgentDiff}
                    onFork={forkUnopenedAgent}
                    onHide={hideUnopenedAgent}
                    onKill={killUnopenedAgent}
                  />
                ))}
              </div>
            )}
          </section>
        )}

        {emptyState}
      </SidebarScrollArea>

      <LocationManagerDialog
        open={locationManagerOpen}
        onOpenChange={setLocationManagerOpen}
      />

      {worktreeAgentTarget && (
        <WorktreeAgentDialog
          desktopId={worktreeAgentTarget.desktopId}
          host={worktreeAgentTarget.host}
          initialPath={worktreeAgentTarget.initialPath}
          initialProvider={worktreeAgentTarget.initialProvider}
          onClose={() => setWorktreeAgentTarget(null)}
        />
      )}
    </div>
  );
}

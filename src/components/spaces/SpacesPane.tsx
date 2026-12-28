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
  movePanelsToDesktop,
  openAgentPanelOnDesktop,
} from "@/lib/workspace/dock";
import { openTerminalOnDesktop } from "@/lib/workspace/dock/terminalOpen";
import { useLocationAdd } from "@/components/spaces/useLocationAdd";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  beginSpacesRowDrag,
  endSpacesRowDrag,
  type SpacesDragItem,
  writeSpacesPaneDragData,
} from "@/lib/spaces/spacesDrag";
import { setPaneDragImage } from "@/lib/workspace/pane/paneDragImage";
import { t } from "@/lib/i18n";
import { SpacesAddLocationMenu } from "@/components/spaces/SpacesAddLocationMenu";
import { SpacesPaneHeader } from "@/components/spaces/SpacesPaneHeader";
import { SpacesEmptyState } from "@/components/spaces/SpacesEmptyState";
import { SpacesDesktopSection } from "@/components/spaces/SpacesDesktopSection";
import { SpacesOpenRowList } from "./SpacesOpenRowList";
import { restoreHiddenFilePaneOnDesktop } from "@/lib/files/fileViewerPane";
import { useHiddenFilePanes } from "@/lib/workspace/pane/hiddenFilePanesStore";
import { usePaneRows } from "./usePaneRows";
import { groupSpacePanes } from "@/lib/spaces/spacesHierarchy";
import { DesktopAddMenuButton } from "@/components/spaces/DesktopAddMenuButton";
import { LocationManagerDialog } from "@/components/spaces/LocationManagerDialog";
import { useSpacesPaneState } from "./useSpacesPaneState";
import { useRepositoryQuickAdd } from "./useRepositoryQuickAdd";
import { SidebarScrollArea } from "@/components/ui/scroll-area";
import { useSidebarScrollMemory } from "@/components/sidebar/useSidebarScrollMemory";
import { useDiffReviewCapabilities } from "@/components/scm/useDiffReviewCapabilities";
import { standaloneDiffSource } from "@/lib/scm/review/diffReviewCapability";
import type { PaneRow } from "./spacesRowTypes";
import { useSpacesSelection } from "@/components/spaces/useSpacesSelection";
import { useSpacesCollapsedGroups } from "@/lib/spaces/spacesCollapsedGroupsStore";
import { normalizeSpacesQuery } from "@/lib/spaces/spacesSearch";
import { useSpacesPaneUi } from "@/lib/spaces/spacesPaneUiStore";
import { spacesEmptyStateKind } from "@/lib/spaces/spacesEmptyState";

export function SpacesPane() {
  useSurfaceCommit("commit.agentList");
  const paneState = useSpacesPaneState();
  const {
    desktops,
    projects,
    activeDesktopId,
    setActiveDesktop,
    readAgents,
  } = paneState;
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
  const { onAddRepositoryAgent } = useRepositoryQuickAdd();
  const normalizedQuery = normalizeSpacesQuery(query);
  const collapsed = useSpacesCollapsedGroups((state) => state.collapsed);
  const hierarchy = useMemo(
    () => groupSpacePanes(desktops, spaces, normalizedQuery, collapsed),
    [desktops, spaces, normalizedQuery, collapsed],
  );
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
    resolveDragItems,
  } = useSpacesSelection({
    spaces,
    selectionOrder: hierarchy.selectionOrder,
    diffCapabilities,
    probeDiffCapability,
  });
  const onCloseConfirm = useCallback(() => void confirmClose(), [confirmClose]);

  // Stable handlers read the latest pane rows after each commit.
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
    !hierarchy.groups.length ||
    (!normalizedQuery && !spaces.length && !projects.length)
      ? spacesEmptyStateKind({
          query: normalizedQuery,
          hasLocations: projects.length > 0,
        })
      : null;
  const emptyState = emptyKind && (
    <SpacesEmptyState
      kind={emptyKind}
      onAddFolder={() => void pickLocalFolder()}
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
            {activeDesktop && (
              <DesktopAddMenuButton
                desktop={activeDesktop}
                sshFolder={hierarchy.sshFolders.get(activeDesktop.id)}
                onAddAgent={onAddRepositoryAgent}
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
              sshFolder={hierarchy.sshFolders.get(desktop.id)}
              onAddAgent={onAddRepositoryAgent}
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

        {emptyState}
      </SidebarScrollArea>

      <LocationManagerDialog
        open={locationManagerOpen}
        onOpenChange={setLocationManagerOpen}
      />
    </div>
  );
}

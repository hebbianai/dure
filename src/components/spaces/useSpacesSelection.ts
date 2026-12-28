// Spaces 행의 다중선택·컨텍스트 메뉴 액션 훅 — SpacesPane에서 추출.
//
// 왜 추출인가: SpacesPane이 898줄로 god-file 라쳇 상한(900)에 붙어 있어, 다음
// Spaces 작업이 몇 줄만 더해도 게이트에 걸린다. 이 블록(선택 상태 + 클릭/시프트
// 범위 선택 + 우클릭 메뉴 핸들러 + 일괄 managed 전환)은 렌더와 독립적인 가장 큰
// 응집 단위라 통째로 옮겼다. 동작 변화 없음 — 코드 이동만.
//
// 핸들러 정체성 규약(원본 주석 유지): 행 memo가 깨지지 않게 핸들러는 정체성을
// 고정하고 최신 상태는 ref로 읽는다. 렌더 중 대입은 중단된 렌더의 값이 남는
// concurrent 함정이라 커밋 직후(paint 전) 갱신한다.
import {
  useCallback,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
} from "react";
import { ask, message as messageDialog } from "@tauri-apps/plugin-dialog";
import { movePanelsToDesktop, openAgentPanel } from "@/lib/workspace/dock";
import { openSessionDiffPanel } from "@/lib/workspace/dock/openScmPanel";
import { navigateToPanel } from "@/lib/workspace/dock/panelFocusHandoff";
import {
  closeSpacePanes,
  type PaneCloseTarget,
} from "@/lib/spaces/closeSpacePanes";
import { t } from "@/lib/i18n";
import { showErrorToast } from "@/lib/toast";
import { switchProviderRowAccount } from "@/lib/terminal/terminalProviderAccountSwitch";
import { useStore } from "@/store";
import type { Provider } from "@/types";
import {
  availableStandaloneDiff,
  standaloneDiffSource,
} from "@/lib/scm/review/diffReviewCapability";
import { forkAgent } from "@/lib/agents/fork";
import { serverStartFailure } from "@/lib/agents/serverStartFailure";
import { hmuxManagedPromotionAvailability } from "@/lib/hmux/conversion/hmuxManagedPromotionEligibility";
import { runHmuxSessionConversionBatch } from "@/lib/hmux/conversion/hmuxSessionConversionBatch";
import { resolveSpacesDragItems } from "@/lib/spaces/spacesDrag";
import {
  type RowAt,
  rowAnchorAfterClick,
  rowClickOf,
  rowKeysAfterClick,
  rowPicksTargets,
  rowPicksWithin,
} from "@/lib/ui/rowPicks";
import { DEFAULT_UI_PREFS } from "@/lib/settings/uiPrefs";
import {
  paneRemovalLabel,
  paneRemovalQuestion,
} from "@/lib/spaces/spacesRemovalAction";
import type { SpaceMenuHandlers } from "@/components/spaces/SpacesRows";
import type { PaneRow as SpaceRow } from "./spacesRowTypes";
import type { useDiffReviewCapabilities } from "@/components/scm/useDiffReviewCapabilities";
import { sessionRuntimeDisplayState } from "@/lib/sessions/runtime/sessionRuntimeDisplayState";

type DiffReview = ReturnType<typeof useDiffReviewCapabilities>;

function currentManagedPromotion(space: SpaceRow) {
  if (
    !space.sessionId ||
    space.kind !== "term" ||
    space.agentId ||
    space.managedPromotion === "hidden"
  )
    return "hidden";
  const state = useStore.getState();
  const runtime = state.sessionAgentRuntimeState[space.sessionId];
  return hmuxManagedPromotionAvailability(
    {
      kind: space.kind,
      hostId: space.hostId,
      runtime: space.hmuxRuntime,
      workspaceId: space.hmuxWorkspaceId,
      provider: space.provider,
      displayState: sessionRuntimeDisplayState(runtime),
      busy: runtime?.activity === "working",
      cwd: state.sessionCwd[space.sessionId] || space.cwd,
    },
    state.projects,
  );
}

export function useSpacesSelection({
  spaces,
  selectionOrder,
  diffCapabilities,
  probeDiffCapability,
}: {
  spaces: readonly SpaceRow[];
  /** Keys of the rows on screen, in visual order — rows
   *  behind a fold or a search are not in it. */
  selectionOrder: readonly string[];
  diffCapabilities: DiffReview["capabilities"];
  probeDiffCapability: DiffReview["probe"];
}) {
  const addSpace = useStore((state) => state.addSpace);
  const [selected, setSelected] = useState<ReadonlySet<string>>(
    () => new Set(),
  );
  const [contextMenuKey, setContextMenuKey] = useState<string | null>(null);
  const [conversionBusyKeys, setConversionBusyKeys] = useState<
    ReadonlySet<string>
  >(() => new Set());
  /** The question stays under its anchor. Items are resolved at
   *  arm time so the confirmed action closes exactly what was asked about. */
  const [closeConfirm, setCloseConfirm] = useState<{
    readonly anchorKey: string;
    readonly question: string;
    readonly confirmLabel: string;
    readonly destructive: boolean;
    readonly items: readonly PaneCloseTarget[];
    readonly busy: boolean;
  } | null>(null);
  const conversionInFlight = useRef(new Set<string>());
  const forkInFlight = useRef(new Set<string>());
  const lastClicked = useRef<RowAt | null>(null);
  // Shift ranges walk the rows in the order they are drawn.
  const flatKeys = selectionOrder;
  const selectedPromotionSummary = useMemo(() => {
    let terminals = 0;
    let eligible = 0;
    let deferred = 0;
    for (const space of spaces) {
      if (!selected.has(space.key)) continue;
      if (space.localShellRuntime) terminals++;
      if (space.managedPromotion === "hidden") continue;
      if (space.managedPromotion === "eligible") eligible += 1;
      else deferred += 1;
    }
    return { eligible, deferred, terminals };
  }, [selected, spaces]);

  const stateRef = useRef({ spaces, flatKeys, selected, diffCapabilities });
  useLayoutEffect(() => {
    stateRef.current = { spaces, flatKeys, selected, diffCapabilities };
  });

  const clearSelection = useCallback(() => setSelected(new Set()), []);
  // Rows that leave the screen (folded away, filtered out, closed) leave the
  // selection with them: a bulk action acts on what the person can see.
  useLayoutEffect(() => {
    setSelected((prev) => rowPicksWithin(prev, flatKeys));
  }, [flatKeys]);

  const onSpaceClick = useCallback(
    (event: MouseEvent, key: string, desktopId: string) => {
      const order = stateRef.current.flatKeys;
      const anchor = lastClicked.current;
      // Spaces draws each row once, so its key finds its place.
      const clicked = { key };
      const click = rowClickOf(event, anchor, order);
      // From the latest picks: two clicks can land before a render.
      setSelected((keys) =>
        rowKeysAfterClick(keys, anchor, clicked, click, order),
      );
      lastClicked.current = rowAnchorAfterClick(anchor, clicked, click);
      // A plain click goes to its pane; a modified click only picks.
      if (click === "plain") {
        const row = stateRef.current.spaces.find((space) => space.key === key);
        if (row) navigateToPanel(desktopId, row.panelId ?? key);
      } else event.preventDefault();
    },
    [],
  );

  const onContextMenuOpenChange = useCallback(
    (key: string, open: boolean) => {
      setContextMenuKey(open ? key : null);
      if (!open) return;
      const space = stateRef.current.spaces.find(
        (candidate) => candidate.key === key,
      );
      if (!space) return;
      const source = standaloneDiffSource(space);
      if (source) void probeDiffCapability(source);
    },
    [probeDiffCapability],
  );

  // 우클릭 대상: 우클릭한 항목이 선택 안에 있으면 선택 전체, 아니면 그 하나
  const targetSpacesFor = (key: string) => {
    const { spaces: all, selected: sel } = stateRef.current;
    const keys = rowPicksTargets(sel, key);
    return all.filter((space) => keys.has(space.key));
  };

  const targetsFor = (key: string) => {
    return targetSpacesFor(key).map((space) => ({
      panelId: space.panelId ?? space.key,
      fromDesktopId: space.desktopId,
    }));
  };

  /** 드래그 시작 시 함께 움직일 항목 — 선택 규칙은 우클릭 대상과 동일하다. */
  const resolveDragItems = useCallback((key: string) => {
    const { spaces: all, selected: sel } = stateRef.current;
    return resolveSpacesDragItems(all, sel, key);
  }, []);

  const forkRegisteredAgent = useCallback(
    (agentId: string, desktopId: string, provider: Provider) => {
      if (forkInFlight.current.has(agentId)) return;
      forkInFlight.current.add(agentId);
      void forkAgent(agentId, provider)
        .then((forked) => openAgentPanel(desktopId, forked))
        .catch((error) =>
          messageDialog(t("common.forkFailed", { e: serverStartFailure(error) ?? String(error) }), {
            kind: "error",
          }),
        )
        .finally(() => forkInFlight.current.delete(agentId));
    },
    [],
  );

  const runClose = useCallback(async (items: readonly PaneCloseTarget[]) => {
    const receipt = await closeSpacePanes(items);
    // Closing the pane would hide a program that may still run, so a
    // terminal that could not be ended is never sent to its X.
    const terminals = receipt.failed.filter(
      (item) => item.localShellRuntime,
    ).length;
    const panes = receipt.failed.length - terminals;
    const failures = [
      terminals === 1 && t("spaces.actions.endFailed.one"),
      terminals > 1 && t("spaces.actions.endFailed.other", { n: terminals }),
      panes > 0 && t("spaces.actions.closeFailed", { n: panes }),
    ].filter(Boolean);
    if (failures.length > 0) showErrorToast(failures.join(" "));
    setSelected(new Set());
  }, []);

  const menuHandlers = useMemo<SpaceMenuHandlers>(
    () => ({
      onViewDiff: (key) => {
        const space = stateRef.current.spaces.find(
          (candidate) => candidate.key === key,
        );
        if (!space) return;
        const source = availableStandaloneDiff(
          space,
          stateRef.current.diffCapabilities,
        );
        if (source && space.sessionId) {
          openSessionDiffPanel(
            space.desktopId,
            space.sessionId,
            source,
            space.title,
          );
        }
      },
      onPromoteManaged: async (key) => {
        const { spaces: currentSpaces, selected: currentSelection } =
          stateRef.current;
        const targetKeys = rowPicksTargets(currentSelection, key);
        const candidates = currentSpaces.filter(
          (space) =>
            targetKeys.has(space.key) &&
            currentManagedPromotion(space) !== "hidden",
        );
        const eligible = candidates.filter(
          (space) =>
            currentManagedPromotion(space) === "eligible" &&
            Boolean(space.sessionId && space.hmuxWorkspaceId) &&
            !conversionInFlight.current.has(space.key),
        );
        if (eligible.length === 0) {
          return;
        }
        const busyKeys = eligible.map((space) => space.key);
        for (const busyKey of busyKeys) {
          conversionInFlight.current.add(busyKey);
        }
        setConversionBusyKeys((current) => {
          const next = new Set(current);
          for (const busyKey of busyKeys) next.add(busyKey);
          return next;
        });
        try {
          const result = await runHmuxSessionConversionBatch(
            eligible.map((space) => ({
              key: space.key,
              request: {
                sourceSessionId: space.sessionId!,
                sourceWorkspaceId: space.hmuxWorkspaceId,
                sourceSessionName: space.hmuxSessionName,
                panelId: space.panelId ?? space.key,
                target: "managed",
              },
            })),
            candidates.length - eligible.length,
            ({ title, message }) => ask(message, { title, kind: "warning" }),
          );
          if (result.failures.length > 0) {
            await messageDialog(
              t("spaces.managed.convertPartialFailure", {
                converted: result.converted.length,
                failed: result.failures.length,
                error: String(result.failures[0]?.error),
              }),
              { title: t("common.hmuxSwitch.title"), kind: "warning" },
            );
          }
          if (result.accepted) setSelected(new Set());
        } catch (error) {
          await messageDialog(
            t("common.hmuxSwitch.failed", { error: String(error) }),
            { title: t("common.hmuxSwitch.title"), kind: "error" },
          );
        } finally {
          for (const busyKey of busyKeys) {
            conversionInFlight.current.delete(busyKey);
          }
          setConversionBusyKeys((current) => {
            const next = new Set(current);
            for (const busyKey of busyKeys) next.delete(busyKey);
            return next;
          });
        }
      },
      onSwitchAccount: (key, accountId) => {
        const space = stateRef.current.spaces.find((c) => c.key === key);
        if (space)
          switchProviderRowAccount(
            space,
            accountId,
            useStore.getState().setActiveAccount,
          );
      },
      onMoveToDesktop: async (key, desktopId) => {
        // 드래그 드롭과 같은 의미: 이미 대상에 있는 항목은 거르고, 이동 후
        // 선택만 비운다 — 대상 데스크탑을 활성화하지는 않는다(드롭과 동일).
        const items = targetsFor(key).filter(
          (item) => item.fromDesktopId !== desktopId,
        );
        if (items.length === 0) return;
        await movePanelsToDesktop(items, desktopId);
        setSelected(new Set());
      },
      onMoveToNewDesktop: async (key) => {
        // 대상이 비어 있는 채 먼저 mount되면 Workspace가 기본 터미널을
        // 생성한다. persisted move를 먼저 커밋한 뒤 활성화해 그 race를 막는다.
        const targetDesktopId = addSpace({ activate: false });
        const receipt = await movePanelsToDesktop(
          targetsFor(key),
          targetDesktopId,
        );
        if (receipt.movedPanelIds.length > 0) {
          useStore.getState().setActiveSpace(targetDesktopId, "reveal");
        } else if (!receipt.error) {
          // 이 액션이 만든 아직 비활성·빈 데스크탑만 되돌린다.
          useStore.getState().removeSpace(targetDesktopId);
        }
        setSelected(new Set());
      },
      onClose: (key) => {
        const spaces = targetSpacesFor(key);
        const items = spaces.map((space) => ({
          panelId: space.panelId ?? space.key,
          desktopId: space.desktopId,
          kind: space.kind,
          component: space.component,
          agentId: space.agentId,
          hidden: space.hidden,
          localShellRuntime: space.localShellRuntime,
          sourceEpoch: space.sourceEpoch,
          sourceSessionId: space.sourceSessionId,
          sourceWorkspaceId: space.sourceWorkspaceId,
        }));
        if (!items.length) return;
        const terminals = items.filter((row) => row.localShellRuntime).length;
        const agents = items.filter(
          (row) => row.kind === "agent" || row.agentId,
        ).length;
        const question = paneRemovalQuestion(
          items.length,
          terminals,
          agents,
          spaces.some((space) => space.pinned) &&
            (useStore.getState().uiPrefs?.confirmClosePinnedTab ??
              DEFAULT_UI_PREFS.confirmClosePinnedTab),
        );
        if (!question) {
          setCloseConfirm(null);
          void runClose(items);
          return;
        }
        setCloseConfirm({
          anchorKey: key,
          destructive: terminals > 0,
          question,
          confirmLabel: paneRemovalLabel(items.length, terminals),
          items,
          busy: false,
        });
      },
    }),
    [addSpace, runClose],
  );

  const cancelCloseConfirm = useCallback(() => setCloseConfirm(null), []);
  const confirmClose = useCallback(async () => {
    if (!closeConfirm || closeConfirm.busy) return;
    setCloseConfirm({ ...closeConfirm, busy: true });
    try {
      await runClose(closeConfirm.items);
    } finally {
      setCloseConfirm(null);
    }
  }, [closeConfirm, runClose]);

  return {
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
  };
}

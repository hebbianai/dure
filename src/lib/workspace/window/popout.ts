import { pendingAgentChatDraftMoves } from "@/lib/agents/chat/agentChatDraftMove";
import { withAgentChatDraftMoves } from "@/lib/agents/chat/agentChatDraftMoveCoordinator";
import { confirmArrivingAgentChatDrafts } from "@/lib/agents/chat/agentChatDraftMoveRecovery";
import { popoutWindowLabel } from "./windowLabel";
import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import { planDesktopPaneMove } from "@/lib/workspace/desktop/desktopPaneMove";
import { tellPaneMoveFailed } from "@/lib/workspace/pane/paneMoveFailureNotice";
import { enqueuePaneMove } from "@/lib/workspace/pane/paneMoveQueue";
import { agentForChatPane, prepareAgentChatDraftTarget, revalidateAgentChatDraftTarget } from "@/lib/agents/chat/agentChatDraftInput";
import {
  extractPanelIdsFromLayout,
  isLayoutWithoutPanes,
  removePanelIdsFromLayout,
} from "@/lib/workspace/layout/layoutLifecycle";
import { composeReturnLayout } from "@/lib/workspace/window/popoutReturnLayout";
import { publishLayoutPush } from "@/lib/workspace/layout/layoutPushChannel";
import { closePopoutWindow, openPopoutWindow } from "@/lib/workspace/window/windows";
import { useStore } from "@/store";
import type { Space } from "@/types";

/** The regular Space a popout Space's panes return to: its origin Space while
 *  that Space still exists, otherwise the first regular Space. */
export function popoutReturnTargetSpace(
  spaces: readonly Space[],
  popoutDesktopId: string,
): Space | undefined {
  const desktop = spaces.find((d) => d.id === popoutDesktopId);
  if (desktop?.kind !== "popout") return undefined;
  const origin = desktop.originSpaceId
    ? spaces.find((d) => d.id === desktop.originSpaceId && d.kind !== "popout")
    : undefined;
  const target = origin ?? spaces.find((d) => d.kind !== "popout");
  return target && target.id !== popoutDesktopId ? target : undefined;
}

/** A popout Space is named after its one pane, in full: what shows the name
 * shortens it to the room it has (#4663). */
function popoutDesktopName(title: string | undefined): string | undefined {
  return title?.trim() || undefined;
}

/** Stage an empty destination and observe native creation before retiring any
 * source pane. Revalidate the source after the await and preserve its current
 * selected groups through the same layout commit used by ordinary moves. */
export async function popOutPanels(
  fromDesktopId: string,
  panelIds: readonly string[],
): Promise<string | null> {
  const from = getDockview(fromDesktopId);
  if (!from || panelIds.length === 0) return null;
  const ids = new Set(panelIds);
  const selected = [...ids].map((id) => from.getPanel(id));
  if (selected.some((panel) => !panel)) return null;
  const draftTargets = [...ids].flatMap((panelId) => {
    const owner = { desktopId: fromDesktopId, panelId };
    const agent = agentForChatPane(owner);
    return agent ? [{ owner, target: prepareAgentChatDraftTarget(agent) }] : [];
  });

  const layout = from.toJSON();
  const target = extractPanelIdsFromLayout(layout, ids);
  if (!target) return null;
  const items = [...ids].map((panelId) => ({ panelId, fromDesktopId }));

  const name =
    panelIds.length === 1 ? popoutDesktopName(from.getPanel(panelIds[0])?.title) : undefined;
  const newDesktopId = useStore.getState().addSpace({
    name,
    activate: false,
    kind: "popout",
    originSpaceId: fromDesktopId,
    initialLayout: removePanelIdsFromLayout(target, ids),
    // 닫을 때 원래 슬롯 복원용 — 분리 직전의 원본 레이아웃(pane 포함).
    returnLayout: layout,
  });

  const stagedDestinationIsEmpty = () => {
    const state = useStore.getState();
    const space = state.spaces.find((candidate) => candidate.id === newDesktopId);
    const stagedLayout = state.layouts[newDesktopId];
    return space?.kind === "popout" && space.originSpaceId === fromDesktopId &&
      isLayoutWithoutPanes(stagedLayout);
  };
  const draftPending = () =>
    Object.values(useStore.getState().chatDraftMoves).some((move) =>
      move.role === "source" && move.transfer.destination.desktopId === newDesktopId);
  const compensateEmptyDestination = () => {
    if (stagedDestinationIsEmpty() && !draftPending()) {
      useStore.getState().removeSpace(newDesktopId);
      // The window opened for this move has nothing left to show.
      void closePopoutWindow(newDesktopId).catch((error) =>
        console.error(`[pane popout:${fromDesktopId}] the empty window stayed open`, error));
    }
    return null;
  };
  /** A move that failed ends here: a pane that stayed says so, and the Space
   * and window opened for the move are removed if they are still empty. A
   * Space kept for a draft move that is still to be settled goes once it is,
   * if it is empty then. */
  const moveFailed = () => {
    tellPaneMoveFailed(items);
    if (draftPending()) {
      const stop = useStore.subscribe(() => {
        if (draftPending()) return;
        stop();
        compensateEmptyDestination();
      });
    }
    return compensateEmptyDestination();
  };
  try {
    if (!(await openPopoutWindow(newDesktopId, name))) return moveFailed();
    const { commitDesktopPaneMove } = await import("@/lib/workspace/dock");
    return await enqueuePaneMove(async () => {
      if (getDockview(fromDesktopId) !== from ||
          !useStore.getState().spaces.some((space) => space.id === fromDesktopId) ||
          selected.some((panel) => !panel || from.getPanel(panel.id) !== panel) ||
          !stagedDestinationIsEmpty()) return moveFailed();
      for (const { owner, target } of draftTargets) revalidateAgentChatDraftTarget(target, owner);
      await withAgentChatDraftMoves(
        items, newDesktopId, () => {
          if (getDockview(fromDesktopId) !== from || selected.some((panel) => !panel || from.getPanel(panel.id) !== panel) || !stagedDestinationIsEmpty())
            throw new Error("The popout layout changed while transferring drafts.");
      const currentLayout = from.toJSON();
      const currentTarget = extractPanelIdsFromLayout(currentLayout, ids);
      if (!currentTarget) throw new Error("The selected popout groups changed.");
      const plan = planDesktopPaneMove({
        ...useStore.getState().layouts,
        [fromDesktopId]: currentLayout,
        [newDesktopId]: currentTarget,
      }, items, newDesktopId);
      if (plan.error || plan.movedPanelIds.length !== ids.size) throw new Error("The selected popout panes changed.");
      return commitDesktopPaneMove({
        ...plan,
        updates: { ...plan.updates, [newDesktopId]: currentTarget },
        touchedDesktopIds: [...new Set([...plan.touchedDesktopIds, newDesktopId])],
      }, newDesktopId);
        }, { newWindowLabel: popoutWindowLabel(newDesktopId) },
      );
      return newDesktopId;
    });
  } catch (error) {
    console.error(`[pane popout:${fromDesktopId}]`, error);
    return moveFailed();
  }
}

/** The returns under way, by popout Space. */
const returning = new Map<string, Promise<boolean>>();

/** Returns every pane of a popout Space to the Space it came from, the reverse
 *  of tear-out; when that Space is gone, to the first regular Space. When all
 *  of them moved, the popout Space is removed, and this window closes if it is
 *  the window of that Space. The move goes through the saved layout, so it
 *  reaches a Space that another window shows.
 *
 *  Panes whose move back failed stay in their Space, and the first of them
 *  says so. A return that ends in an error is logged and answers false. A
 *  caller that asks while a return of that Space is under way joins it: the
 *  pane menu and a closing window share one. */
export function returnPopoutPanels(popoutDesktopId: string): Promise<boolean> {
  let underWay = returning.get(popoutDesktopId);
  if (!underWay) {
    underWay = returnPanels(popoutDesktopId)
      .catch((error) => {
        console.error(`[pane return:${popoutDesktopId}]`, error);
        return false;
      })
      .finally(() => returning.delete(popoutDesktopId));
    returning.set(popoutDesktopId, underWay);
  }
  return underWay;
}

async function returnPanels(popoutDesktopId: string): Promise<boolean> {
  // A draft still arriving in this Space is confirmed first. Begun over it, the
  // move back is refused, and its window stays open for a move that only had
  // to be settled (#3635).
  try {
    await confirmArrivingAgentChatDrafts(popoutDesktopId);
  } catch (error) {
    console.error(`[pane return:${popoutDesktopId}]`, error);
    return false;
  }
  const state = useStore.getState();
  const desktop = state.spaces.find((d) => d.id === popoutDesktopId);
  if (desktop?.kind !== "popout") return false;
  const targetId = popoutReturnTargetSpace(state.spaces, popoutDesktopId)?.id;
  if (!targetId) return false;

  const api = getDockview(popoutDesktopId);
  const panelIds = api?.panels.map((panel) => panel.id) ?? [];
  if (panelIds.length === 0) return false;
  const { movePanelsToDesktop } = await import("@/lib/workspace/dock");
  const receipt = await movePanelsToDesktop(
    panelIds.map((panelId) => ({ panelId, fromDesktopId: popoutDesktopId })),
    targetId,
  );
  if (receipt.movedPanelIds.length !== panelIds.length) return false;

  // 원래 슬롯 복원(사용자 요청): 원본 pane 집합이 분리 시점과 같으면 append
  // 대신 분리 직전 지오메트리를 되살린다. 패널 params는 항상 현재 값을 쓴다
  // (분리 중 세션 재시작 등으로 갱신된 저널을 스냅샷으로 되감지 않기 위함 —
  // 상세는 composeReturnLayout 주석). 집합이 달라졌으면 append 결과 유지.
  if (targetId === desktop.originSpaceId && desktop.returnLayout !== undefined) {
    const composed = composeReturnLayout(
      desktop.returnLayout,
      useStore.getState().layouts[targetId],
    );
    if (composed !== null) {
      useStore.getState().saveLayout(targetId, composed);
      publishLayoutPush([targetId]);
    }
  }

  useStore.getState().removeSpace(popoutDesktopId);
  const { initialDesktopId, initialPopoutDesktopId } = await import("@/lib/workspace/window/windows");
  // 구(?desktop)·신(?popout) 창 문법 모두 자기 창 판정에 포함 — 컨텍스트 메뉴의
  // "원래 위치로 되돌리기"가 창을 좀비로 남기지 않게 (리뷰 지적).
  if (
    initialDesktopId() === popoutDesktopId ||
    initialPopoutDesktopId() === popoutDesktopId
  ) {
    const { getCurrentWindow } = await import("@tauri-apps/api/window");
    await getCurrentWindow().close().catch(() => {});
  }
  return true;
}

/** Whether a popout window is to stay open once its panes were asked to go
 *  back, by "Return" or by the window's own close button: it still shows a
 *  pane of its Space, which could not go back, or has a draft move to settle.
 *  A window with neither closes, and so does one whose Space is gone. */
export function popoutWindowStays(popoutDesktopId: string): boolean {
  const state = useStore.getState();
  const space = state.spaces.find((candidate) => candidate.id === popoutDesktopId);
  if (space?.kind !== "popout") return false;
  return Boolean(
    getDockview(popoutDesktopId)?.panels.length ||
      pendingAgentChatDraftMoves(state.chatDraftMoves, popoutDesktopId).length,
  );
}

import { withAgentChatDraftMoves } from "@/lib/agents/chat/agentChatDraftMoveCoordinator";
import { agentRelationFactsOf } from "@/lib/agents/relations/agentRelationFacts";
import { publishLayoutPush } from "@/lib/workspace/layout/layoutPushChannel";
import type { DockviewApi } from "dockview-react";
import {
  dockPanelParameters,
  dockPanelReference,
} from "@/lib/workspace/dock/dockPanelParameters";
import { agentIdFromPaneParameters } from "@/lib/workspace/layout/agentPaneParameters";
import {
  panelDefinitionFromLayout,
  panelsFromLayout,
  type SerializedPanelRef,
} from "@/lib/workspace/layout/layoutLifecycle";
import { sessionIdForPane } from "@/lib/workspace/layout/paneSessionReference";
import { openRemoteHmuxTerminal } from "@/lib/hmux/remote/remoteHmuxTerminalSession";
import { useStore } from "@/store";
import type { Agent, Space } from "@/types";
import type { TerminalPaneBindingV1 } from "@/lib/terminal/terminalBinding";
import {
  moveFailure,
  planDesktopPaneMove,
  snapshotAffectedLayouts,
  type DesktopPaneMoveItem,
  type DesktopPaneMovePlan,
  type MovePanelsToDesktopReceipt,
} from "@/lib/workspace/desktop/desktopPaneMove";
import {
  dockviewRegistry as registry,
  movingPanels,
} from "@/lib/workspace/dock/dockRegistry";
import { requestDesktopPrewarm } from "@/lib/workspace/desktop/desktopPrewarm";
import {
  requestSpaceWindow,
  type SpaceWindowAction,
  thisWindowShows,
} from "@/lib/workspace/window/spaceWindow";
import { tellPaneMoveFailed } from "@/lib/workspace/pane/paneMoveFailureNotice";
import { enqueuePaneMove } from "@/lib/workspace/pane/paneMoveQueue";
import {
  paneSplitTargetForPanel,
} from "@/lib/workspace/pane/paneSplitFromParams";
import type { PaneSplitPaneParams } from "@/lib/workspace/pane/paneSplitTarget";
import { PaneCommandError } from "@/lib/workspace/pane/paneCommandError";
import { retargetMovedHiddenPanes } from "@/lib/workspace/pane/paneVisibility";
import { getDragState, setDragState } from "@/lib/workspace/pane/paneDragState";
import { presentAgentPanelOnDockview } from "@/lib/workspace/dock/openAgentPanel";
import type {
  WorkerColumnAdmission,
  WorkerPaneUnplaced,
} from "@/lib/workspace/dock/workerColumnPlacement";
import { createLocalTerminal } from "@/lib/workspace/dock/localTerminal";
import type { PanelPosition } from "@/lib/workspace/pane/panePlacement";

export type PaneSplitDirection = "right" | "below";

export interface CreateTerminalPaneRequest {
  referenceSessionId: string;
  referencePanelId?: string;
  direction: PaneSplitDirection;
  cwd?: string;
}

export interface CreateTerminalPaneReceipt {
  desktopId: string;
  referencePanelId: string;
  panelId: string;
  sessionId: string;
  runtime: "hmux_session_v1" | "hmux_standalone_v1" | "hmux_managed_v1";
  source: "local" | "ssh";
  hostId: string;
  binding: TerminalPaneBindingV1;
  direction: PaneSplitDirection;
  cwd?: string;
}

interface PaneMatch {
  desktopId: string;
  api: DockviewApi;
  panel: DockviewApi["panels"][number];
}

type PaneReference = string | { agentId: string };

function matchesPaneReference(
  pane: SerializedPanelRef,
  reference: PaneReference,
  agents: readonly Agent[],
): boolean {
  return typeof reference === "string"
    ? sessionIdForPane(pane, agents) === reference
    : pane.component === "agent" &&
      agentIdFromPaneParameters(pane.params) === reference.agentId;
}

function paneReferenceLabel(reference: PaneReference): string {
  return typeof reference === "string"
    ? `session ${reference}`
    : `agent ${reference.agentId}`;
}

function isLivePanel(api: DockviewApi, panel: DockviewApi["panels"][number]): boolean {
  return (
    api.getPanel(panel.id) === panel &&
    api.groups.includes(panel.group) &&
    panel.group.element.isConnected
  );
}

function findMountedPanelById(panelId: string): PaneMatch[] {
  const matches: PaneMatch[] = [];
  for (const [desktopId, api] of registry) {
    const panel = api.getPanel(panelId);
    if (panel && isLivePanel(api, panel)) {
      matches.push({ desktopId, api, panel });
    }
  }
  return matches;
}

function findMountedPaneMatches(
  reference: PaneReference,
  referencePanelId?: string,
): PaneMatch[] {
  const matches: PaneMatch[] = [];
  const { agents } = useStore.getState();
  for (const [desktopId, api] of registry) {
    for (const panel of api.panels) {
      if (!isLivePanel(api, panel)) continue;
      if (referencePanelId && panel.id !== referencePanelId) continue;
      if (matchesPaneReference(dockPanelReference(panel), reference, agents)) {
        matches.push({ desktopId, api, panel });
      }
    }
  }
  return matches;
}

async function preparePersistedPaneDesktop(
  reference: PaneReference,
  referencePanelId?: string,
): Promise<void> {
  const state = useStore.getState();
  const desktopIds = Object.entries(state.layouts)
    .filter(([, layout]) =>
      panelsFromLayout(layout).some((pane) =>
        (!referencePanelId || pane.id === referencePanelId) &&
        matchesPaneReference(pane, reference, state.agents),
      ),
    )
    .map(([desktopId]) => desktopId);

  if (desktopIds.length === 0) return;
  if (desktopIds.length > 1) {
    throw new PaneCommandError(
      "pane_ambiguous",
      `${paneReferenceLabel(reference)} is persisted in ${desktopIds.length} spaces`,
    );
  }

  const [desktopId] = desktopIds;
  requestDesktopPrewarm(desktopId);
  const deadline = Date.now() + 2500;
  while (Date.now() < deadline) {
    if (
      findMountedPaneMatches(reference, referencePanelId).some(
        (match) => match.desktopId === desktopId,
      )
    ) {
      return;
    }
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
}

async function preparePersistedPanelDesktop(
  panelId: string,
  mayMount?: (space: Space) => boolean,
): Promise<void> {
  const state = useStore.getState();
  const desktopIds = Object.entries(state.layouts)
    .filter(([, layout]) => panelDefinitionFromLayout(layout, panelId) !== undefined)
    .map(([desktopId]) => desktopId);
  if (desktopIds.length === 0) return;
  if (desktopIds.length > 1) {
    throw new PaneCommandError(
      "pane_ambiguous",
      `pane ${panelId} is persisted in ${desktopIds.length} spaces`,
    );
  }

  const [desktopId] = desktopIds;
  const space = state.spaces.find((row) => row.id === desktopId);
  if (mayMount && !(space && mayMount(space))) return;
  requestDesktopPrewarm(desktopId);
  const deadline = Date.now() + 2500;
  while (Date.now() < deadline) {
    if (findMountedPanelById(panelId).some((match) => match.desktopId === desktopId)) {
      return;
    }
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
}

async function resolveReferencedPane(
  reference: PaneReference,
  referencePanelId?: string,
): Promise<PaneMatch> {
  let matches = findMountedPaneMatches(reference, referencePanelId);
  if (matches.length === 0) {
    await preparePersistedPaneDesktop(reference, referencePanelId);
    matches = findMountedPaneMatches(reference, referencePanelId);
  }

  if (matches.length === 0) {
    throw new PaneCommandError(
      "pane_not_found",
      `no pane owns ${paneReferenceLabel(reference)}`,
    );
  }
  if (matches.length > 1) {
    throw new PaneCommandError(
      "pane_ambiguous",
      `${paneReferenceLabel(reference)} is visible in ${matches.length} panes`,
    );
  }

  return matches[0];
}

/**
 * Resolve one pane by terminal session and split relative to it. A pane on an
 * inactive desktop is prepared without changing visible selection; persisted
 * layout is only used for exact discovery and is never edited directly.
 */
export async function createTerminalPaneRelativeToSession(
  request: CreateTerminalPaneRequest,
  claim?: () => Promise<boolean>,
): Promise<CreateTerminalPaneReceipt> {
  const referenceSessionId = request.referenceSessionId.trim();
  const referencePanelId = request.referencePanelId?.trim() || undefined;
  if (!referenceSessionId || !["right", "below"].includes(request.direction)) {
    throw new PaneCommandError(
      "invalid_request",
      "referenceSessionId and direction (right|below) are required",
    );
  }
  const { desktopId, api, panel } = await resolveReferencedPane(
    referenceSessionId,
    referencePanelId,
  );
  if (claim && !(await claim())) {
    throw new PaneCommandError("request_expired", "pane request expired before mutation");
  }
  const livePanel = api.getPanel(panel.id);
  if (!livePanel || !isLivePanel(api, livePanel)) {
    throw new PaneCommandError(
      "pane_not_found",
      `pane for session ${referenceSessionId} detached before mutation`,
    );
  }

  const currentState = useStore.getState();
  const pane = dockPanelReference(livePanel);
  if (
    livePanel !== panel ||
    sessionIdForPane(pane, currentState.agents) !== referenceSessionId
  ) {
    throw new PaneCommandError("pane_changed", "the reference pane changed before creation");
  }
  const params = pane.params as PaneSplitPaneParams;
  // Use the same split-location owner as the UI, with only the current
  // content's inputs. A matching session does not make a terminal an Agent.
  const target = paneSplitTargetForPanel(pane, params);
  const cwd = request.cwd?.trim() || target.cwd;

  const position = {
    referencePanel: livePanel.id,
    direction: request.direction,
  } as const;
  if (target.kind === "ssh") {
    const host = currentState.sshHosts.find(
      (candidate) => candidate.id === target.hostId,
    );
    if (!host) {
      throw new PaneCommandError(
        "invalid_request",
        `SSH host ${target.hostId} is unavailable`,
      );
    }
    const remote = await openRemoteHmuxTerminal({
      api,
      desktopId,
      hostId: host.id,
      hostName: host.name,
      cwd,
      position,
    });
    return {
      desktopId,
      referencePanelId: panel.id,
      panelId: remote.panelId,
      sessionId: remote.sessionId,
      runtime: remote.binding.runtime,
      source: "ssh",
      hostId: host.id,
      binding: remote.binding,
      direction: request.direction,
      cwd,
    };
  }
  const local = await createLocalTerminal({ api, desktopId, cwd, position });
  return {
    desktopId,
    referencePanelId: panel.id,
    panelId: local.panelId,
    sessionId: local.sessionId,
    runtime: local.binding.runtime,
    source: "local",
    hostId: "local",
    binding: local.binding,
    direction: request.direction,
    cwd,
  };
}

// ---------- 데스크탑 간 패널 이동 (탭을 하단 데스크탑 탭으로 드래그) ----------

async function executePanelMove(
  items: readonly DesktopPaneMoveItem[],
  targetDesktopId: string,
  options: { preserveSelection?: boolean; validate?: () => void } = {},
): Promise<MovePanelsToDesktopReceipt> {
  return withAgentChatDraftMoves(items, targetDesktopId, () => {
    // Draft transfer can await another window. Recheck explicit command targets
    // at the synchronous layout boundary before removing anything from source.
    options.validate?.();
    const snapshot = snapshotAffectedLayouts(
      useStore.getState().layouts,
      items,
      targetDesktopId,
      registry,
    );
    if ("errorDesktopId" in snapshot) {
      return moveFailure("layout_snapshot_failed", snapshot.errorDesktopId);
    }
    const plan = planDesktopPaneMove(snapshot.layouts, items, targetDesktopId);
    if (options.preserveSelection) {
      const original = snapshot.layouts[targetDesktopId] as { activeGroup?: string } | undefined;
      const updated = plan.updates[targetDesktopId] as { activeGroup?: string } | undefined;
      if (original?.activeGroup && updated) updated.activeGroup = original.activeGroup;
    }
    const focused = options.preserveSelection ? document.activeElement : null;
    const receipt = commitDesktopPaneMove(plan, targetDesktopId);
    // Dockview reparents reused panel content while projecting the layout. That
    // clears DOM focus even when the focused pane was not moved. Restore only
    // the same surviving element, synchronously; never focus a replacement pane.
    if (focused && focused instanceof HTMLElement && focused.isConnected && document.activeElement !== focused) {
      focused.focus({ preventScroll: true });
    }
    return receipt;
  });
}

/** Commit a freshly planned move without an intervening await. Ordinary moves
 * and popout share this layout writer, removal guard and projection order. */
export function commitDesktopPaneMove(
  plan: DesktopPaneMovePlan,
  targetDesktopId: string,
): MovePanelsToDesktopReceipt {
  if (plan.error || plan.movedPanelIds.length === 0) {
    return {
      ...plan,
      projectedDesktopIds: [],
      projectionFailedDesktopIds: [],
    };
  }

  useStore.setState((state) => ({
    layouts: { ...state.layouts, ...plan.updates },
  }));

  const projectedDesktopIds: string[] = [];
  const projectionFailedDesktopIds: string[] = [];
  const guardedPanelIds = new Set(plan.movedPanelIds);
  for (const panelId of guardedPanelIds) movingPanels.add(panelId);
  try {
    const projectionOrder = [
      ...plan.touchedDesktopIds.filter(
        (desktopId) => desktopId !== targetDesktopId,
      ),
      ...(plan.touchedDesktopIds.includes(targetDesktopId)
        ? [targetDesktopId]
        : []),
    ];
    for (const desktopId of projectionOrder) {
      const api = registry.get(desktopId);
      const layout = plan.updates[desktopId];
      if (!api || !layout) continue;
      try {
        api.fromJSON(
          layout as Parameters<DockviewApi["fromJSON"]>[0],
          { reuseExistingPanels: true },
        );
        projectedDesktopIds.push(desktopId);
      } catch (error) {
        projectionFailedDesktopIds.push(desktopId);
        console.error(`[pane move projection:${desktopId}]`, error);
      }
    }
  } finally {
    // Dockview may deliver a removal callback at the end of the current task.
    setTimeout(() => {
      for (const panelId of guardedPanelIds) movingPanels.delete(panelId);
    }, 0);
  }

  // 다른 창에 mount된 데스크탑은 여기서 projection되지 않는다 — 그 창이
  // 포커스 게이트와 무관하게 반영하도록 명시적 push를 알린다 (자기 창은
  // storage 이벤트를 받지 않으므로 전체 touched를 그대로 보내면 된다).
  publishLayoutPush(plan.touchedDesktopIds);

  return retargetMovedHiddenPanes({
    ...plan,
    projectedDesktopIds,
    projectionFailedDesktopIds,
  }, targetDesktopId, useStore.getState().layouts[targetDesktopId]);
}

/** 드래그 중이던 패널을 targetDesktop으로 옮긴다. */
export function movePanelToDesktop(targetDesktopId: string) {
  const s = getDragState();
  setDragState(null);
  if (!s || s.fromDesktopId === targetDesktopId) return;
  void movePanelsToDesktop([s], targetDesktopId);
}

/**
 * 여러 패널을 targetDesktop으로 옮긴다. Persisted layouts가 원본 진실이며
 * source 제거+target 추가를 한 Zustand persist commit으로 쓴 뒤, mounted
 * Dockview는 그 결과를 projection한다. 미마운트·백그라운드 데스크탑도 같은
 * 경로를 쓰고 같은 창의 동시 move는 직렬화한다.
 */
export function movePanelsToDesktop(
  items: readonly DesktopPaneMoveItem[],
  targetDesktopId: string,
): Promise<MovePanelsToDesktopReceipt> {
  return enqueuePaneMove(() => executePanelMove(items, targetDesktopId))
    .catch((error) => {
      console.error(`[pane move:${targetDesktopId}]`, error);
      return moveFailure("move_execution_failed", targetDesktopId);
    })
    .then((receipt) => {
      // A move the person made that failed says so, at a pane that stayed.
      if (receipt.error) tellPaneMoveFailed(items);
      return receipt;
    });
}

/** Explicit UI/CLI move: validate identities inside the same serialized move
 * transaction as drag. No process or session lifecycle operation is involved. */
export function movePaneToSpace(
  panelId: string,
  fromSpaceId: string,
  spaceId: string,
) {
  return enqueuePaneMove(async () => {
    const validate = () => {
      for (const id of [fromSpaceId, spaceId]) {
        if (!useStore.getState().spaces.some((space) => space.id === id)) {
          throw new PaneCommandError("space_not_found", `Space ${id} was not found`);
        }
      }
    };
    validate();
    const state = useStore.getState();
    const source = registry.get(fromSpaceId)?.toJSON() ?? state.layouts[fromSpaceId];
    const target = registry.get(spaceId)?.toJSON() ?? state.layouts[spaceId];
    const atSource = panelsFromLayout(source).some((pane) => pane.id === panelId);
    const atTarget = panelsFromLayout(target).some((pane) => pane.id === panelId);
    if (!atSource && !atTarget) {
      throw new PaneCommandError("pane_not_found", `pane ${panelId} was not found in Space ${fromSpaceId}`);
    }
    if (fromSpaceId === spaceId || !atSource) {
      return { panelId, fromSpaceId, spaceId, moved: false };
    }
    const receipt = await executePanelMove(
      [{ panelId, fromDesktopId: fromSpaceId }],
      spaceId,
      { preserveSelection: true, validate },
    );
    if (receipt.error) {
      throw new PaneCommandError("pane_move_failed", receipt.error.code);
    }
    if (receipt.missingPanelIds.includes(panelId)) {
      throw new PaneCommandError("pane_changed", `pane ${panelId} changed before the move`);
    }
    return {
      panelId,
      fromSpaceId,
      spaceId,
      moved: receipt.movedPanelIds.includes(panelId),
      projectionPending: receipt.projectionFailedDesktopIds.length > 0,
    };
  });
}

/** The pane menu's "Move to Space": the same move, made by the person, so one
 * that failed says so at the pane that stayed. */
export function movePaneToSpaceFromMenu(
  panelId: string,
  fromSpaceId: string,
  spaceId: string,
): Promise<void> {
  return movePaneToSpace(panelId, fromSpaceId, spaceId).then(
    () => undefined,
    (error: unknown) => {
      console.error(`[pane move:${spaceId}]`, error);
      tellPaneMoveFailed([{ panelId, fromDesktopId: fromSpaceId }]);
    },
  );
}

/** Resolve one pane by durable Dockview identity without assuming which
 * terminal session it currently consumes. Transactional handoffs use this to
 * recover when the pane and Agent records are on opposite sides of a CAS. */
export async function resolvePaneById(
  referencePanelId: string,
  mayMount?: (space: Space) => boolean,
): Promise<{ desktopId: string; api: DockviewApi; panelId: string; cwd?: string }> {
  const panelId = referencePanelId.trim();
  if (!panelId) {
    throw new PaneCommandError("invalid_request", "targetPanelId is invalid");
  }
  let matches = findMountedPanelById(panelId);
  if (matches.length === 0) {
    await preparePersistedPanelDesktop(panelId, mayMount);
    matches = findMountedPanelById(panelId);
  }
  if (matches.length === 0) {
    throw new PaneCommandError("pane_not_found", `pane ${panelId} was not found`);
  }
  if (matches.length > 1) {
    throw new PaneCommandError(
      "pane_ambiguous",
      `pane ${panelId} is visible in ${matches.length} spaces`,
    );
  }
  const [{ desktopId, api, panel }] = matches;
  const params = dockPanelParameters(panel) as { cwd?: string };
  return { desktopId, api, panelId: panel.id, cwd: params.cwd };
}

/** Resolve a session or Agent presentation without changing visible selection.
 * Agent queries follow explicit content references across runtime replacements. */
export async function resolvePaneReference(
  reference: PaneReference,
  referencePanelId?: string,
): Promise<{ desktopId: string; api: DockviewApi; panelId: string; cwd?: string }> {
  const normalized = typeof reference === "string"
    ? reference.trim()
    : { agentId: reference.agentId.trim() };
  if (typeof normalized === "string" ? !normalized : !normalized.agentId) {
    throw new PaneCommandError(
      "invalid_request",
      typeof normalized === "string" ? "referenceSessionId is required" : "agentId is required",
    );
  }
  const sessionId = typeof normalized === "string" ? normalized : undefined;
  const panelId = referencePanelId?.trim() || undefined;
  const { desktopId, api, panel } = await resolveReferencedPane(normalized, panelId);
  const { component, params } = dockPanelReference(panel);
  const state = useStore.getState();
  const agentId = component === "agent"
    ? agentIdFromPaneParameters(params)
    : undefined;
  const agent = state.agents.find((candidate) => candidate.id === agentId);
  const paneCwd = component === "agent" ? agent?.worktreePath : params.cwd;
  const cwd =
    (sessionId ? state.sessionCwd[sessionId] : undefined) ||
    (typeof paneCwd === "string" ? paneCwd : undefined);
  return { desktopId, api, panelId: panel.id, cwd };
}

export function openAgentPanel(
  desktopId: string,
  agent: Agent,
  position?: PanelPosition,
  preferredPanelId?: string,
): string | false {
  const opened = openRunAgentPanel(desktopId, agent, position, preferredPanelId);
  return typeof opened === "string" ? opened : false;
}

/** Open an Agent's pane for a Run presentation. With `"readable"`, a new
 * worker whose lead's column has no readable cell left gets no pane, and the
 * answer says so (#1304). */
export function openRunAgentPanel(
  desktopId: string,
  agent: Agent,
  position?: PanelPosition,
  preferredPanelId?: string,
  admission: WorkerColumnAdmission = "always",
): string | WorkerPaneUnplaced | false {
  const api = registry.get(desktopId);
  if (!api) return false;
  const presented = presentAgentPanelOnDockview({
    desktopId,
    api,
    agent,
    position,
    preferredPanelId,
    relationFacts: agentRelationFactsOf(useStore.getState()),
    admission,
  });
  return presented && "panel" in presented ? presented.panel.id : presented;
}

/** Opens something in a Space that may not be mounted here: goes to the Space
 *  and runs the action once its Dockview is mounted. Adding to a Space has to
 *  show the result, so the switch is part of it (as in navigateToPanel). It
 *  gives up quietly when nothing is mounted within about five seconds, as
 *  when the Space was removed. A Space that only another window shows
 *  (`thisWindowShows`) is not acted on here, not even on a copy of it that a
 *  pane lookup left mounted in this window: its own window comes forward and
 *  does `elsewhere`, which says the same action as data. A caller that gives
 *  none only brings that window forward. */
export function withDesktopDockview(
  desktopId: string,
  action: (api: DockviewApi) => void,
  elsewhere?: SpaceWindowAction,
): void {
  // A removed Space never becomes the active one (it can be removed while a
  // dialog is open).
  const space = useStore.getState().spaces.find((desktop) => desktop.id === desktopId);
  if (!space) return;
  if (!thisWindowShows(space)) {
    requestSpaceWindow(desktopId, elsewhere);
    return;
  }
  useStore.getState().setActiveSpace(desktopId, "reveal");
  const run = (attempt: number) => {
    const api = registry.get(desktopId);
    if (api) {
      action(api);
      return;
    }
    if (attempt >= 25) return;
    setTimeout(() => run(attempt + 1), 200);
  };
  run(0);
}

/** Opens an agent's pane on a Space, wherever that Space is shown. */
export function openAgentPanelOnDesktop(desktopId: string, agent: Agent): void {
  withDesktopDockview(desktopId, () => openAgentPanel(desktopId, agent), {
    kind: "open-agent",
    agentId: agent.id,
  });
}

import type { DockviewApi } from "dockview-react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HmuxSessionSummary } from "@/lib/ipc";

const mocks = vi.hoisted(() => ({
  emit: vi.fn(),
  listSessions: vi.fn(),
  createManagedShell: vi.fn(),
  stopManaged: vi.fn(),
  upgradeStandalone: vi.fn(),
  layoutPush: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  emit: mocks.emit,
}));

vi.mock("@/lib/ipc", () => ({
  hmux: {
    createManagedShell: mocks.createManagedShell,
    listSessions: mocks.listSessions,
    stopManaged: mocks.stopManaged,
    upgradeStandalone: mocks.upgradeStandalone,
  },
  homeDir: vi.fn(),
  inspectLocalDirectory: vi.fn(async (path: string) => path),
}));
vi.mock("@/lib/hmux/identity/exactHmuxSessionInspection", () => ({
  inspectHmuxSessionExact: async (target: {
    sessionId: string;
    workspaceId: string;
  }) => {
    // The IPC command refuses any other field, as the backend does.
    const extra = Object.keys(target).filter(
      (key) => key !== "sessionId" && key !== "workspaceId",
    );
    if (extra.length > 0) throw new Error(`unknown field \`${extra[0]}\``);
    return (await mocks.listSessions()).find(
      (session: { sessionId: string; workspaceId: string }) =>
        session.sessionId === target.sessionId &&
        session.workspaceId === target.workspaceId,
    );
  },
}));

vi.mock("@/lib/workspace/layout/layoutPushChannel", () => ({
  publishLayoutPush: mocks.layoutPush,
}));

import { registerDockview, unregisterDockview } from "@/lib/workspace/dock/dockRegistry";
import {
  HMUX_STANDALONE_RETARGETED_EVENT,
  applyStandaloneHmuxRetargetSync,
  inspectStandaloneHmuxPaneSet,
  prepareStandaloneHmuxPaneSet,
  projectStandaloneHmuxRetargetLayouts,
  retargetHmuxStandaloneTerminalPanel,
  retargetStandaloneHmuxPaneSet,
} from "@/lib/hmux/standalone/standaloneHmuxPaneSet";
import { handleStandaloneHmuxUpgrade } from "@/lib/hmux/standalone/standaloneHmuxUpgradeCli";
import { paneBindingLineage } from "@/lib/terminal/paneBindingLineage";
import { emitCallsFor } from "@/test/emitCalls";
import {
  hmuxLocalBinding,
  hmuxStandaloneBinding,
	type TerminalPaneBindingV1,
} from "@/lib/terminal/terminalBinding";
import { useStore } from "@/store";
import { hmuxSessionSummaryFixture } from "@/test/agentFixtures";

const legacyLocalBinding = (sessionId: string) =>
  ({
    schemaVersion: 1,
    runtime: "legacy_session_v1",
    source: "local",
    hostId: "local",
    sessionId,
  }) as unknown as TerminalPaneBindingV1;

const desktopId = "desktop-1";
const sourceSessionId = "standalone_c55e3056a3c6";
const sourcePanelId = `term:${sourceSessionId}`;
const siblingPanelId = "term:observer";
const legacySessionId = "legacy-retired";
const legacyPanelId = `term:${legacySessionId}`;
const workspaceId = "workspace-1";
let registered: DockviewApi | undefined;
let siblingUpdateAttempts = 0;
let failSiblingUpdateOnce = false;
let hideSiblingPanel = false;

interface TerminalPanelDefinition {
  id: string;
  contentComponent: string;
  params: {
    sessionId: string;
    cwd: string;
    binding: TerminalPaneBindingV1;
  };
}

beforeEach(() => {
  mocks.emit.mockResolvedValue(undefined);
});

function summary(): HmuxSessionSummary {
  return hmuxSessionSummaryFixture({
    sessionId: sourceSessionId,
    sessionName: "daily-driver",
    workspaceId,
    sessionClass: "standalone",
    inputAllowed: true,
    detachOnly: false,
    terminalEpoch: "epoch-1",
    outputSeq: "7",
  });
}

function replacementSummary(): HmuxSessionSummary {
  return {
    ...summary(),
    sessionId: "standalone_replacement",
    hostBuildVersion: "build-current",
    terminalEpoch: "epoch-2",
    outputSeq: "0",
  };
}

/** A standalone source pane plus a read-only observer of the same Host. */
function standalonePaneSetLayout(panelId = sourcePanelId) {
  const panels: Record<string, TerminalPanelDefinition> = {
    [panelId]: {
      id: panelId,
      contentComponent: "terminal",
      params: {
        sessionId: sourceSessionId,
        cwd: "/repo",
        binding: hmuxStandaloneBinding(sourceSessionId, workspaceId),
      },
    },
    [siblingPanelId]: {
      id: siblingPanelId,
      contentComponent: "terminal",
      params: {
        sessionId: sourceSessionId,
        cwd: "/repo",
        binding: hmuxLocalBinding(sourceSessionId, workspaceId),
      },
    },
  };
  return {
    grid: {
      root: {
        type: "branch",
        data: [
          {
            type: "leaf",
            data: {
              id: "group-1",
              views: [panelId, siblingPanelId],
              activeView: panelId,
            },
          },
        ],
      },
    },
    panels,
  };
}

function mount(layout: ReturnType<typeof standalonePaneSetLayout>) {
  const group = {
    element: { isConnected: true },
  };
  const panels = Object.values(layout.panels).map((definition) => {
    const panel = {
      ...definition,
      group,
      api: {
        get component() { return definition.contentComponent; },
        getParameters: () => panel.params,
        updateParameters: vi.fn((params: Record<string, unknown>) => {
          if (panel.id === siblingPanelId) {
            siblingUpdateAttempts += 1;
            if (failSiblingUpdateOnce && siblingUpdateAttempts === 1) {
              throw new Error("fault injection: sibling WebView update failed");
            }
          }
          panel.params = params as typeof panel.params;
          definition.params = params as typeof definition.params;
        }),
        setActive: vi.fn(),
      },
    };
    return panel;
  });
  const api = {
    panels,
    groups: [group],
    getPanel: (panelId: string) =>
      hideSiblingPanel && panelId === siblingPanelId
        ? undefined
        : panels.find((panel) => panel.id === panelId),
    toJSON: () => structuredClone(layout),
  } as unknown as DockviewApi;
  registerDockview(desktopId, api);
  registered = api;
  return api;
}

afterEach(() => {
  if (registered) unregisterDockview(desktopId, registered);
  registered = undefined;
  mocks.emit.mockReset();
  mocks.listSessions.mockReset();
  mocks.createManagedShell.mockReset();
  mocks.stopManaged.mockReset();
  mocks.upgradeStandalone.mockReset();
  mocks.layoutPush.mockReset();
  siblingUpdateAttempts = 0;
  failSiblingUpdateOnce = false;
  hideSiblingPanel = false;
  useStore.setState({ layouts: {} });
});

describe("restored standalone pane-set recovery", () => {
  it.each(["slot", "launcher:previous", "agent:previous", sourcePanelId])("inspects, attaches and replays the exact terminal at %s", async (panelId) => {
    const layout = standalonePaneSetLayout(panelId);
    layout.panels[siblingPanelId].contentComponent = "launcher";
    layout.panels[siblingPanelId].params = { ...layout.panels[panelId].params };
    const api = mount(layout);
    useStore.setState({ layouts: { [desktopId]: layout } });
    mocks.listSessions.mockResolvedValue([summary()]);

    const inspected = await inspectStandaloneHmuxPaneSet(panelId);
    expect(inspected.source).toMatchObject({ panelId, sessionId: sourceSessionId, workspaceId });
    expect(inspected.consumers.map((consumer) => consumer.panelId)).toEqual([panelId]);
    const prepared = await prepareStandaloneHmuxPaneSet(inspected);
    const result = await retargetStandaloneHmuxPaneSet(prepared, { kind: "recovery", operationId: `recover-${panelId}`, replacement: replacementSummary() });
    expect(result.primary.panelId).toBe(panelId);
    expect(result.primary.sessionId).toBe(replacementSummary().sessionId);
    expect(await applyStandaloneHmuxRetargetSync(result.sync)).toBe(true);
    expect(api.getPanel(panelId)?.params?.sessionId).toBe(replacementSummary().sessionId);
    expect(api.getPanel(siblingPanelId)?.params?.sessionId).toBe(sourceSessionId);
    // Recovery goes on with the source shell: its pane remembers the source.
    const recovered = [{ sessionId: sourceSessionId, workspaceId }];
    expect(paneBindingLineage(api.getPanel(panelId)?.params ?? {})).toEqual(recovered);
    expect(paneBindingLineage(panelParams(useStore.getState().layouts[desktopId], panelId))).toEqual(recovered);

    const attached = await retargetHmuxStandaloneTerminalPanel({ panelId, sessionId: replacementSummary().sessionId, workspaceId, cwd: "/current" });
    expect(attached.panelId).toBe(panelId);
    expect(api.getPanel(panelId)?.params?.cwd).toBe("/current");
    expect(paneBindingLineage(api.getPanel(panelId)?.params ?? {})).toEqual(recovered);
  });

  it.each(["agent", "launcher", "other"])("never treats %s content at an old terminal ID as a terminal", async (contentComponent) => {
    const layout = standalonePaneSetLayout();
    layout.panels[sourcePanelId].contentComponent = contentComponent;
    const api = mount(layout);
    useStore.setState({ layouts: { [desktopId]: layout } });
    const before = structuredClone(layout);
    mocks.listSessions.mockResolvedValue([summary()]);
    await expect(inspectStandaloneHmuxPaneSet(sourcePanelId)).rejects.toMatchObject({ code: "invalid_request" });
    await expect(retargetHmuxStandaloneTerminalPanel({ panelId: sourcePanelId, sessionId: "different", workspaceId })).rejects.toMatchObject({ code: "invalid_request" });
    expect(api.toJSON()).toEqual(before);
  });

  it("does not project a late handoff over changed content carrying old binding fields", () => {
    const layout = standalonePaneSetLayout();
    const source = hmuxStandaloneBinding(sourceSessionId, workspaceId);
    layout.panels[sourcePanelId].contentComponent = "launcher";
    const result = projectStandaloneHmuxRetargetLayouts({ [desktopId]: layout }, {
      schemaVersion: 1, operation: "recovery", operationId: "late-operation", source,
      target: hmuxStandaloneBinding("replacement", workspaceId),
      consumers: [{ desktopId, panelId: sourcePanelId, sourceTransportSessionId: sourceSessionId, state: "source" }],
    });
    expect(result.conflicts).toEqual([`${desktopId}:${sourcePanelId}`]);
    expect(result.layouts[desktopId]).toEqual(layout);
  });

  it("persists and pushes an authoritative cwd for an already attached pane", async () => {
    const layout = standalonePaneSetLayout();
    layout.panels[sourcePanelId].params.cwd = "/old";
    mount(layout);
    useStore.setState({ layouts: { [desktopId]: layout } });

    await retargetHmuxStandaloneTerminalPanel({
      panelId: sourcePanelId,
      sessionId: sourceSessionId,
      workspaceId,
      cwd: "/repo/HebbianIDE/.worktrees/task",
    });

    expect(
      panelParams(useStore.getState().layouts[desktopId], sourcePanelId).cwd,
    ).toBe("/repo/HebbianIDE/.worktrees/task");
    expect(mocks.layoutPush).toHaveBeenCalledWith([desktopId]);
  });

  it("enumerates the source and its observer as one pane set", async () => {
    const layout = standalonePaneSetLayout();
    mount(layout);
    useStore.setState({ layouts: { [desktopId]: layout } });
    mocks.listSessions.mockResolvedValue([summary()]);

    await expect(
      inspectStandaloneHmuxPaneSet(sourcePanelId),
    ).resolves.toMatchObject({
      source: {
        desktopId,
        panelId: sourcePanelId,
        sessionId: sourceSessionId,
        workspaceId,
        cwd: "/repo",
      },
      sourceSummary: { sessionId: sourceSessionId },
      consumers: [
        {
          panelId: siblingPanelId,
          sourceTransportSessionId: sourceSessionId,
          state: "observer",
        },
        {
          panelId: sourcePanelId,
          sourceTransportSessionId: sourceSessionId,
          state: "source",
        },
      ],
    });
  });

  it("treats a pane on the retired legacy runtime as unbound", async () => {
    const layout = standalonePaneSetLayout();
    layout.panels[legacyPanelId] = {
      id: legacyPanelId,
      contentComponent: "terminal",
      params: {
        sessionId: legacySessionId,
        cwd: "/other",
        binding: legacyLocalBinding(legacySessionId),
      },
    };
    mount(layout);
    useStore.setState({ layouts: { [desktopId]: layout } });
    mocks.listSessions.mockResolvedValue([summary()]);

    await expect(
      inspectStandaloneHmuxPaneSet(legacyPanelId),
    ).rejects.toMatchObject({ code: "invalid_request" });
    await expect(
      inspectStandaloneHmuxPaneSet(sourcePanelId),
    ).resolves.toMatchObject({
      consumers: [{ panelId: siblingPanelId }, { panelId: sourcePanelId }],
    });
  });

  it("acts on the replacement once Hmux has retired the recovered source", async () => {
    const layout = standalonePaneSetLayout();
    mount(layout);
    useStore.setState({ layouts: { [desktopId]: layout } });
    mocks.listSessions.mockResolvedValue([summary()]);
    const prepared = await prepareStandaloneHmuxPaneSet(
      await inspectStandaloneHmuxPaneSet(sourcePanelId),
    );
    await retargetStandaloneHmuxPaneSet(prepared, {
      kind: "recovery",
      operationId: `standalone_rehost_${sourceSessionId}`,
      replacement: replacementSummary(),
    });

    // While the source is still known, the pane names it, so a retried
    // recovery replays the same operation.
    await expect(
      inspectStandaloneHmuxPaneSet(sourcePanelId),
    ).resolves.toMatchObject({ source: { sessionId: sourceSessionId } });

    // Its Host then dies too: the next recovery is the replacement's own.
    mocks.listSessions.mockResolvedValue([replacementSummary()]);
    const next = await inspectStandaloneHmuxPaneSet(sourcePanelId);
    expect(next.source).toMatchObject({
      panelId: sourcePanelId,
      sessionId: replacementSummary().sessionId,
      workspaceId,
    });
    expect(next.sourceSummary?.sessionId).toBe(replacementSummary().sessionId);
    expect(
      next.consumers.map(({ panelId, state }) => [panelId, state]).sort(),
    ).toEqual([
      [siblingPanelId, "source"],
      [sourcePanelId, "source"],
    ]);
  });

  it("atomically promotes the observer and converges a one-shot live failure", async () => {
    const layout = standalonePaneSetLayout();
    mount(layout);
    useStore.setState({ layouts: { [desktopId]: layout } });
    mocks.listSessions.mockResolvedValue([summary()]);

    const inspected = await inspectStandaloneHmuxPaneSet(sourcePanelId);
    const prepared = await prepareStandaloneHmuxPaneSet(inspected);
    const promoted = useStore.getState().layouts[desktopId];
    expect(panelParams(promoted, sourcePanelId).binding).toEqual(
      hmuxStandaloneBinding(sourceSessionId, workspaceId),
    );
    expect(panelParams(promoted, siblingPanelId).binding).toEqual(
      hmuxStandaloneBinding(sourceSessionId, workspaceId),
    );

    siblingUpdateAttempts = 0;
    failSiblingUpdateOnce = true;
    const receipt = await retargetStandaloneHmuxPaneSet(prepared, {
      kind: "upgrade",
      operationId: `upgrade_${sourceSessionId}`,
      replacement: replacementSummary(),
    });

    expect(receipt.pendingPanelIds).toEqual([]);
    expect(receipt.panes.map((pane) => pane.panelId).sort()).toEqual([
      siblingPanelId,
      sourcePanelId,
    ]);
    expect(receipt.panes.every((pane) => pane.cwd === undefined)).toBe(true);
    expect(siblingUpdateAttempts).toBe(2);
    const retargeted = useStore.getState().layouts[desktopId];
    for (const panelId of [sourcePanelId, siblingPanelId]) {
      expect(panelParams(retargeted, panelId)).not.toHaveProperty("cwd");
      expect(panelParams(retargeted, panelId)).toMatchObject({
        sessionId: replacementSummary().sessionId,
        binding: hmuxStandaloneBinding(
          replacementSummary().sessionId,
          workspaceId,
        ),
        hmuxStandaloneHandoff: {
          operationId: `upgrade_${sourceSessionId}`,
          sourceSessionId,
          sourceTransportSessionId: sourceSessionId,
          targetSessionId: replacementSummary().sessionId,
        },
      });
    }
  });

  it("does not report completion while a mounted pane is pending live projection", async () => {
    const layout = standalonePaneSetLayout();
    mount(layout);
    useStore.setState({ layouts: { [desktopId]: layout } });
    mocks.listSessions.mockResolvedValue([summary()]);
    const prepared = await prepareStandaloneHmuxPaneSet(
      await inspectStandaloneHmuxPaneSet(sourcePanelId),
    );

    hideSiblingPanel = true;
    await expect(
      retargetStandaloneHmuxPaneSet(prepared, {
        kind: "upgrade",
        operationId: `upgrade_${sourceSessionId}`,
        replacement: replacementSummary(),
      }),
    ).rejects.toMatchObject({ code: "pane_changed" });
    expect(
      panelParams(useStore.getState().layouts[desktopId], siblingPanelId)
        .binding,
    ).toEqual(
      hmuxStandaloneBinding(replacementSummary().sessionId, workspaceId),
    );
  });

  it("converges when a mounted sibling remounts during bounded retry", async () => {
    const layout = standalonePaneSetLayout();
    mount(layout);
    useStore.setState({ layouts: { [desktopId]: layout } });
    mocks.listSessions.mockResolvedValue([summary()]);
    const prepared = await prepareStandaloneHmuxPaneSet(
      await inspectStandaloneHmuxPaneSet(sourcePanelId),
    );

    hideSiblingPanel = true;
    setTimeout(() => {
      hideSiblingPanel = false;
    }, 30);
    await expect(
      retargetStandaloneHmuxPaneSet(prepared, {
        kind: "upgrade",
        operationId: `upgrade_remount_${sourceSessionId}`,
        replacement: replacementSummary(),
      }),
    ).resolves.toMatchObject({ pendingPanelIds: [] });

    const sibling = registered?.getPanel(siblingPanelId) as
      | { params: Record<string, unknown> }
      | undefined;
    expect(sibling?.params.binding).toEqual(
      hmuxStandaloneBinding(replacementSummary().sessionId, workspaceId),
    );
  });

  it("replays the durable handoff when a pane remounts after bounded retry expires", async () => {
    vi.useFakeTimers();
    try {
      const layout = standalonePaneSetLayout();
      mount(layout);
      useStore.setState({ layouts: { [desktopId]: layout } });
      mocks.listSessions.mockResolvedValue([summary()]);
      const prepared = await prepareStandaloneHmuxPaneSet(
        await inspectStandaloneHmuxPaneSet(sourcePanelId),
      );

      hideSiblingPanel = true;
      const retarget = expect(
        retargetStandaloneHmuxPaneSet(prepared, {
          kind: "upgrade",
          operationId: `upgrade_late_remount_${sourceSessionId}`,
          replacement: replacementSummary(),
        }),
      ).rejects.toMatchObject({ code: "pane_changed" });
      await vi.advanceTimersByTimeAsync(1_000);
      await retarget;
      expect(
        emitCallsFor(mocks.emit, HMUX_STANDALONE_RETARGETED_EVENT),
      ).toHaveLength(1);

      if (registered) unregisterDockview(desktopId, registered);
      registered = undefined;
      hideSiblingPanel = false;
      const remounted = mount(standalonePaneSetLayout());
      await vi.runAllTimersAsync();

      const sibling = remounted.getPanel(siblingPanelId) as
        | { params: Record<string, unknown> }
        | undefined;
      expect(sibling?.params.binding).toEqual(
        hmuxStandaloneBinding(replacementSummary().sessionId, workspaceId),
      );
      expect(
        emitCallsFor(mocks.emit, HMUX_STANDALONE_RETARGETED_EVENT),
      ).toHaveLength(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("fails closed when a pre-enumerated sibling changes before promotion", async () => {
    const layout = standalonePaneSetLayout();
    const otherObserverPanelId = "term:observer-2";
    layout.panels[otherObserverPanelId] = {
      ...layout.panels[siblingPanelId],
      id: otherObserverPanelId,
      params: { ...layout.panels[siblingPanelId].params },
    };
    mount(layout);
    useStore.setState({ layouts: { [desktopId]: layout } });
    mocks.listSessions.mockResolvedValue([summary()]);
    const inspected = await inspectStandaloneHmuxPaneSet(sourcePanelId);
    const sibling = registered?.getPanel(siblingPanelId);
    sibling?.api.updateParameters({
      ...sibling.params,
      sessionId: "unrelated-session",
      binding: hmuxStandaloneBinding(
        "unrelated-session",
        "unrelated-workspace",
      ),
    });

    await expect(prepareStandaloneHmuxPaneSet(inspected)).rejects.toThrow(
      /consumers changed before handoff/,
    );
    const persisted = useStore.getState().layouts[desktopId];
    expect(panelParams(persisted, otherObserverPanelId).binding).toEqual(
      hmuxLocalBinding(sourceSessionId, workspaceId),
    );
  });

  it("replays the original durable upgrade identity after the CLI response is lost", async () => {
    const layout = standalonePaneSetLayout();
    mount(layout);
    useStore.setState({ layouts: { [desktopId]: layout } });
    mocks.listSessions.mockResolvedValue([summary()]);
    mocks.upgradeStandalone
      .mockResolvedValueOnce({
        sourceSessionId,
        sourceWorkspaceId: workspaceId,
        targetBuildId: "build-current",
        action: "upgrade_standalone_with_current_build",
        outcome: "rehosted",
        replayed: false,
        requiresConfirmation: false,
        replacementSession: replacementSummary(),
      })
      .mockResolvedValueOnce({
        sourceSessionId,
        sourceWorkspaceId: workspaceId,
        targetBuildId: "build-current",
        action: "upgrade_standalone_with_current_build",
        outcome: "rehosted",
        replayed: true,
        requiresConfirmation: false,
        replacementSession: replacementSummary(),
      });

    const params = {
      name: "daily-driver",
      targetPanelId: sourcePanelId,
      confirmRestart: true,
    };
    await expect(
      handleStandaloneHmuxUpgrade(params, async () => true),
    ).resolves.toMatchObject({ ok: true });
    await expect(
      handleStandaloneHmuxUpgrade(params, async () => true),
    ).resolves.toMatchObject({
      ok: true,
      upgrade: { replayed: true },
    });

    expect(mocks.upgradeStandalone).toHaveBeenCalledTimes(2);
    for (const [request] of mocks.upgradeStandalone.mock.calls) {
      expect(request).toMatchObject({
        upgradeId: `upgrade_${sourceSessionId}`,
        sessionId: sourceSessionId,
        workspaceId,
      });
    }
    const retargets = emitCallsFor(
      mocks.emit,
      HMUX_STANDALONE_RETARGETED_EVENT,
    );
    expect(retargets[retargets.length - 1]?.[1]).toEqual(
      expect.objectContaining({
        consumers: expect.arrayContaining([
          expect.objectContaining({
            panelId: siblingPanelId,
            sourceTransportSessionId: sourceSessionId,
          }),
        ]),
      }),
    );
    const replayPayload = retargets[retargets.length - 1]?.[1];
    const staleWebview = projectStandaloneHmuxRetargetLayouts(
      { [desktopId]: standalonePaneSetLayout() },
      replayPayload,
    );
    expect(staleWebview.conflicts).toEqual([]);
    expect(
      panelParams(staleWebview.layouts[desktopId], siblingPanelId).binding,
    ).toEqual(
      hmuxStandaloneBinding(replacementSummary().sessionId, workspaceId),
    );
  });

  it("keeps an already-current source as a successful no-op", async () => {
    const layout = standalonePaneSetLayout();
    mount(layout);
    useStore.setState({ layouts: { [desktopId]: layout } });
    mocks.listSessions.mockResolvedValue([summary()]);
    mocks.upgradeStandalone.mockResolvedValue({
      sourceSessionId,
      sourceWorkspaceId: workspaceId,
      targetBuildId: "build-current",
      action: "upgrade_standalone_with_current_build",
      outcome: "already_current",
      replayed: false,
      requiresConfirmation: false,
      replacementSession: summary(),
    });

    const standaloneResult = await handleStandaloneHmuxUpgrade(
      {
        name: "daily-driver",
        targetPanelId: sourcePanelId,
      },
      async () => true,
    );
    expect(standaloneResult).toMatchObject({
      ok: true,
      upgrade: { outcome: "already_current" },
      panes: [{ sessionId: sourceSessionId }, { sessionId: sourceSessionId }],
    });
    expect(
      emitCallsFor(mocks.emit, HMUX_STANDALONE_RETARGETED_EVENT),
    ).toHaveLength(0);
  });

  it("replaces a confirmed legacy managed local shell in the same pane before stopping its exact source", async () => {
    const layout = standalonePaneSetLayout();
    layout.panels[sourcePanelId].params.binding = hmuxLocalBinding(
      sourceSessionId,
      "dure-local-shells-v1",
    ) as never;
    mount(layout);
    useStore.setState({ layouts: { [desktopId]: layout } });
    const sourceStopFence = {
      runnerPrincipal: "local-user",
      runnerInstance: "runner-source",
      channelEpoch: "1",
      hostInstanceId: "host-source",
      terminalEpoch: "terminal-source",
    };
    mocks.listSessions.mockResolvedValue([
      {
        sessionId: sourceSessionId,
        workspaceId: "dure-local-shells-v1",
        sessionClass: "managed",
        lifecycle: "ready",
        manifestLifecycle: "ready",
        health: "compatible_old_healthy",
        inputAllowed: true,
        detachOnly: false,
        terminalEpoch: "terminal-source",
        stopFence: sourceStopFence,
        outputSeq: "25",
        capabilities: [],
      },
    ]);
    mocks.createManagedShell.mockImplementation(async (request) => ({
      idempotencyKey: request.idempotencyKey,
      outcome: "created",
      session: {
        sessionId: request.sessionId,
        workspaceId: request.workspaceId,
        sessionClass: "managed",
        lifecycle: "ready",
        manifestLifecycle: "ready",
        health: "current_healthy",
        inputAllowed: true,
        detachOnly: false,
        terminalEpoch: "terminal-target",
        outputSeq: "0",
        capabilities: ["terminal_state_binary_v1"],
        stopFence: {
          runnerPrincipal: "local-user",
          runnerInstance: "runner-target",
          channelEpoch: "1",
          hostInstanceId: "host-target",
          terminalEpoch: "terminal-target",
        },
      },
    }));
    mocks.stopManaged.mockResolvedValue({ outcome: "stopped" });

    const managedResult = await handleStandaloneHmuxUpgrade(
      {
        name: sourceSessionId,
        targetPanelId: sourcePanelId,
        confirmRestart: true,
      },
      async () => true,
    );
    expect(managedResult).toMatchObject({
      ok: true,
      upgrade: { outcome: "rehosted" },
      pane: { panelId: sourcePanelId, runtime: "hmux_managed_v1" },
    });

    expect(mocks.createManagedShell).toHaveBeenCalledTimes(1);
    expect(mocks.createManagedShell.mock.invocationCallOrder[0]).toBeLessThan(
      mocks.stopManaged.mock.invocationCallOrder[0],
    );
    const createdSessionId = mocks.createManagedShell.mock.calls[0][0].sessionId;
    expect(panelParams(useStore.getState().layouts[desktopId], sourcePanelId)).toMatchObject({
      sessionId: createdSessionId,
      binding: {
        runtime: "hmux_managed_v1",
        sessionId: createdSessionId,
        workspaceId: "dure-local-shells-v1",
      },
    });
    expect(mocks.stopManaged).toHaveBeenCalledWith(
      expect.any(String),
      sourceSessionId,
      "dure-local-shells-v1",
      sourceStopFence,
    );
  });
});

function panelParams(layout: unknown, panelId: string) {
  return (
    layout as {
      panels: Record<string, { params: Record<string, unknown> }>;
    }
  ).panels[panelId].params;
}

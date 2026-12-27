// @vitest-environment jsdom

import { act, cleanup, render, waitFor } from "@testing-library/react";
import { createDockview, type IDockviewPanelProps } from "dockview-react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  homeDir: vi.fn(async () => "/Users/test"),
  resolveRemoteController: vi.fn(),
  remoteManagedStartedHandler: undefined as
    | ((
        marker: import("@/lib/hmux/remote/remoteHmuxCommandBridge").RemoteHmuxManagedStartedMarkerV1,
      ) => void)
    | undefined,
  hmuxExitHandler: undefined as
    | ((
        receipt: import("@/lib/terminal/structuredTerminalRecord").HmuxSessionExitReceipt,
      ) => void)
    | undefined,
  providerConversationIdentityHandler: undefined as
    | ((
        identity: import("@/lib/ipc").HmuxProviderConversationIdentity,
        attachedBinding: import("@/lib/terminal/terminalBinding").HmuxPaneBindingV1,
      ) => void)
    | undefined,
  workingDirectoryHandler: undefined as
    | ((
        workingDirectory: import("@/lib/ipc").HmuxWorkingDirectory,
        attachedBinding: import("@/lib/terminal/terminalBinding").HmuxPaneBindingV1,
      ) => void)
    | undefined,
  terminalBindings: [] as Array<
    import("@/lib/terminal/terminalBinding").TerminalPaneBindingV1 | undefined
  >,
  commitLayout: vi.fn(() => true),
  closePanelById: vi.fn(async () => null),
  splitHandler: undefined as ((direction: "right" | "below") => void) | undefined,
  startTerminal: vi.fn(),
  killHandler: undefined as (() => void) | undefined,
  prepareConversion: vi.fn(),
  commitConversion: vi.fn(),
  createStandalone: vi.fn(),
  attachRecovery: undefined as TerminalAttachRecovery | undefined,
  commitDockviewMutation: vi.fn((input: { mutate: () => unknown }) =>
    input.mutate(),
  ),
  reportCommandPaneExit: vi.fn(),
  notifyTerminalEvent: vi.fn(async () => undefined),
}));

vi.mock("@/components/terminal/TerminalView", () => ({
  TerminalView: (props: {
    binding?: import("@/lib/terminal/terminalBinding").TerminalPaneBindingV1;
    onKill?: () => void;
    attachRecovery?: TerminalAttachRecovery;
    onRemoteManagedStarted?: (
      marker: import("@/lib/hmux/remote/remoteHmuxCommandBridge").RemoteHmuxManagedStartedMarkerV1,
    ) => void;
    onSplit?: (direction: "right" | "below") => void;
    onHmuxSessionExit?: (
      receipt: import("@/lib/terminal/structuredTerminalRecord").HmuxSessionExitReceipt,
    ) => void;
    onProviderConversationIdentity?: (
      identity: import("@/lib/ipc").HmuxProviderConversationIdentity,
      attachedBinding: import("@/lib/terminal/terminalBinding").HmuxPaneBindingV1,
    ) => void;
    onWorkingDirectory?: (
      workingDirectory: import("@/lib/ipc").HmuxWorkingDirectory,
      attachedBinding: import("@/lib/terminal/terminalBinding").HmuxPaneBindingV1,
    ) => void;
  }) => {
    mocks.terminalBindings.push(props.binding);
    mocks.killHandler = props.onKill;
    mocks.attachRecovery = props.attachRecovery;
    mocks.remoteManagedStartedHandler = props.onRemoteManagedStarted;
    mocks.splitHandler = props.onSplit;
    mocks.hmuxExitHandler = props.onHmuxSessionExit;
    mocks.providerConversationIdentityHandler =
      props.onProviderConversationIdentity;
    mocks.workingDirectoryHandler = props.onWorkingDirectory;
    return <div data-testid="terminal" />;
  },
}));

vi.mock("@/components/workspace/WorkspaceRuntimeContext", () => ({
  useWorkspaceDurableLayoutCommit: () => mocks.commitLayout,
  useWorkspaceRuntimeActive: () => true,
  useWorkspaceRuntimeDesktopId: () => "desktop-test",
}));

vi.mock("@/lib/ipc", () => ({
  homeDir: mocks.homeDir,
  hmux: { createStandalone: mocks.createStandalone },
  inspectLocalDirectory: async (path: string) => path,
}));

vi.mock("@/lib/hmux/remote/remoteHmuxControllerResolution", () => ({
  resolveRemoteHmuxStandaloneController: mocks.resolveRemoteController,
}));

vi.mock("@/lib/agents/agentAttentionNotifier", () => ({
  notifyTerminalEvent: mocks.notifyTerminalEvent,
}));

vi.mock("@/lib/workspace/dock/openBrowserPanel", () => ({
  openBrowserPanelOn: vi.fn(),
}));
vi.mock("@/lib/workspace/dock/openCommandTerminal", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/workspace/dock/openCommandTerminal")>()),
  reportCommandPaneExit: mocks.reportCommandPaneExit,
}));
vi.mock("@/lib/workspace/dock/terminalOpen", () => ({
  openTerminal: mocks.startTerminal,
  openTerminalPanel: mocks.startTerminal,
}));
vi.mock("@/lib/workspace/pane/paneCloseCoordinator", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/workspace/pane/paneCloseCoordinator")>()),
  closePanelById: mocks.closePanelById,
}));
vi.mock("@/lib/files/fileViewerPane", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/files/fileViewerPane")>()),
  openFileViewerOn: vi.fn(),
}));

// Regression guard: TerminalPanel itself never starts a conversion. The
// explicit pane-header action owns it (see the idle-agent test below).
vi.mock("@/lib/hmux/conversion/hmuxSessionConversionWorkflow", () => ({
  prepareHmuxSessionConversion: mocks.prepareConversion,
  commitPreparedHmuxSessionConversion: mocks.commitConversion,
}));

vi.mock("@/lib/workspace/dock/explicitDockviewCommit", () => ({
  commitExplicitDockviewMutation: mocks.commitDockviewMutation,
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({
  confirm: vi.fn(async () => true),
  message: vi.fn(),
}));

import {
  TerminalPanel,
  type TerminalPanelParams,
} from "@/components/panels/TerminalPanel";
import { setLang } from "@/lib/i18n";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { hmuxSessionMetadataFixture } from "@/test/agentFixtures";
import {
  acceptRemoteHmuxAttachReceipt,
  beginRemoteHmuxPaneTransition,
} from "@/lib/hmux/remote/remoteHmuxPaneTransition";
import {
  hmuxManagedBinding,
  hmuxStandaloneBinding,
  remoteHmuxManagedBinding,
  remoteHmuxStandaloneBinding,
} from "@/lib/terminal/terminalBinding";
import type { TerminalAttachRecovery } from "@/lib/terminal/terminalAttachRecovery";
import type { TerminalPaneBindingV1 } from "@/lib/terminal/terminalBinding";
import { useStore } from "@/store";
import { dockviewRegistry } from "@/lib/workspace/dock/dockRegistry";
import { paneActionSnapshot } from "@/lib/workspace/pane/paneActionRegistry";

const legacyLocalBinding = (sessionId: string) =>
  ({
    schemaVersion: 1,
    runtime: "legacy_session_v1",
    source: "local",
    hostId: "local",
    sessionId,
  }) as unknown as TerminalPaneBindingV1;

function panelProps(
  params: TerminalPanelParams,
  updateParameters = vi.fn(),
  panelId = "term:panel-under-test",
): IDockviewPanelProps<TerminalPanelParams> {
  const panelApi = {
    id: panelId,
    component: "terminal",
    setTitle: vi.fn(),
    updateParameters: (next: TerminalPanelParams) => {
      panel.params = next;
      updateParameters(next);
    },
    close: vi.fn(),
  };
  const panel = { params, api: panelApi };
  const props = {
    params,
    api: panelApi,
    containerApi: {
      getPanel: (panelId: string) =>
        panelId === panelApi.id ? panel : undefined,
      toJSON: vi.fn(() => ({ grid: {} })),
    },
  } as unknown as IDockviewPanelProps<TerminalPanelParams>;
  dockviewRegistry.set("desktop-test", props.containerApi);
  return props;
}

beforeEach(() => {
  setLang("en");
  vi.clearAllMocks();
  mocks.killHandler = undefined;
  mocks.attachRecovery = undefined;
  mocks.remoteManagedStartedHandler = undefined;
  mocks.resolveRemoteController.mockReset();
  mocks.splitHandler = undefined;
  mocks.hmuxExitHandler = undefined;
  mocks.providerConversationIdentityHandler = undefined;
  mocks.workingDirectoryHandler = undefined;
  mocks.terminalBindings.length = 0;
  mocks.commitLayout.mockReturnValue(true);
  mocks.commitDockviewMutation.mockImplementation((input) => input.mutate());
  mocks.prepareConversion.mockReset();
  mocks.commitConversion.mockReset();
  useStore.setState({
    sessionCwd: {},
    hmuxSessionMetadata: {},
    sessionAgent: {},
    sessionAgentRuntimeState: {},
    sessionTitle: {},
  });
});

afterEach(() => {
  cleanup();
  dockviewRegistry.clear();
});

describe("TerminalPanel", () => {
  const remoteShell = remoteHmuxStandaloneBinding(
    "remote-shell",
    "remote-workspace",
    "ssh-host",
    "bridge-1",
  );
  const managedMarker = {
    schemaVersion: 1,
    event: "managed_started",
    bridgeNonce: "bridge-1",
    sourceSessionId: remoteShell.sessionId,
    sourceWorkspaceId: remoteShell.workspaceId,
    target: {
      sessionId: "managed-codex",
      workspaceId: "provider-workspace",
      sessionClass: "managed",
      lifecycle: "ready",
      providerId: "codex",
      runnerPrincipal: "ssh-user",
      runnerInstance: "runner-1",
      channelEpoch: "1",
      hostInstanceId: "host-1",
      terminalEpoch: "terminal-1",
    },
  } as const;

  it.each([false, true])(
    "presents Codex and restores its SSH shell (local handoff: %s)",
    async (fromLocal) => {
      // Background windows cannot use the focus-gated layout writer.
      mocks.commitLayout.mockReturnValue(false);
      const local = hmuxStandaloneBinding("local-shell", "local-workspace");
      const transition = fromLocal
        ? acceptRemoteHmuxAttachReceipt(
            beginRemoteHmuxPaneTransition(
              local,
              remoteShell.hostId,
              "create-1",
            ),
            { createIdempotencyKey: "create-1", targetBinding: remoteShell },
          )!
        : undefined;
      const update = vi.fn();
      const props = panelProps(
        {
          sessionId: remoteShell.sessionId,
          binding: remoteShell,
          remoteHmuxTransition: transition,
        },
        update,
      );
      mocks.resolveRemoteController.mockResolvedValue({
        session: managedMarker.target,
      });
      const view = render(<TerminalPanel {...props} />);
      act(() => mocks.remoteManagedStartedHandler?.(managedMarker));
      await waitFor(() => expect(update).toHaveBeenCalledTimes(1));
      expect(mocks.commitDockviewMutation).toHaveBeenCalledOnce();
      const managedParams = update.mock.calls[0][0];
      expect(managedParams.binding.sessionId).toBe(
        managedMarker.target.sessionId,
      );
      expect(managedParams.remoteHmuxManagedReturn.sourceBinding).toEqual(
        remoteShell,
      );
      // The pane goes on in the managed Session the shell started, and back:
      // each Session it showed is remembered, so the shell's Runs keep it.
      const shown = (binding: { sessionId: string; workspaceId: string }) => ({
        sessionId: binding.sessionId,
        workspaceId: binding.workspaceId,
      });
      const lineage = (
        through: { sessionId: string; workspaceId: string },
        ...sessions: { sessionId: string; workspaceId: string }[]
      ) => ({ through: shown(through), sessions: sessions.map(shown) });
      expect(managedParams.bindingLineage).toEqual(
        lineage(managedMarker.target, remoteShell),
      );

      // The serialized layout must retain the return address across a remount.
      view.unmount();
      render(
        <TerminalPanel
          {...panelProps(JSON.parse(JSON.stringify(managedParams)), update)}
        />,
      );
      act(() => mocks.hmuxExitHandler?.({ exitCode: 0, reason: "completed" }));
      expect(update).toHaveBeenLastCalledWith({
        sessionId: remoteShell.sessionId,
        binding: remoteShell,
        bindingLineage: lineage(remoteShell, managedMarker.target),
        ...(transition ? { remoteHmuxTransition: transition } : {}),
      });
      expect(update.mock.lastCall?.[0].remoteHmuxManagedReturn).toBeUndefined();
      expect(mocks.commitDockviewMutation).toHaveBeenCalledTimes(2);
      act(() => mocks.hmuxExitHandler?.({ exitCode: 0, reason: "completed" }));
      if (fromLocal) {
        expect(update).toHaveBeenLastCalledWith({
          sessionId: local.sessionId,
          binding: local,
          bindingLineage: lineage(local, managedMarker.target, remoteShell),
        });
      } else {
        expect(update).toHaveBeenCalledTimes(2);
      }
    },
  );

  it("keeps a dead shell's past with its pane when it recovers as a fresh Session", async () => {
    // Automatic after a reboot or a lost Host, or Start fresh: the recovered
    // shell goes on with the pane, so Runs the dead shell started keep it.
    const dead = hmuxStandaloneBinding("dead-shell", "local-workspace");
    mocks.createStandalone.mockResolvedValue({
      sessionId: "fresh-shell",
      workspaceId: "local-workspace",
      capabilities: [],
    });
    const update = vi.fn();
    render(
      <TerminalPanel
        {...panelProps(
          { sessionId: dead.sessionId, binding: dead, cwd: "/repo" },
          update,
        )}
      />,
    );
    await act(() => mocks.attachRecovery!.resume());
    // A fresh interactive shell in the same folder; nothing it ran runs again.
    expect(mocks.createStandalone).toHaveBeenCalledWith(
      expect.objectContaining({ cwd: "/repo" }),
    );
    expect(mocks.createStandalone.mock.lastCall?.[0]).not.toHaveProperty(
      "commandLine",
    );
    expect(update).toHaveBeenLastCalledWith({
      sessionId: "fresh-shell",
      binding: hmuxStandaloneBinding("fresh-shell", "local-workspace"),
      cwd: "/repo",
      bindingLineage: {
        through: { sessionId: "fresh-shell", workspaceId: "local-workspace" },
        sessions: [{ sessionId: dead.sessionId, workspaceId: dead.workspaceId }],
      },
    });
  });

  it("clears completed handoff metadata from the real Dockview layout", async () => {
    const container = document.createElement("div");
    document.body.append(container);
    const api = createDockview(container, {
      createComponent: () => ({
        element: document.createElement("div"),
        init() {},
      }),
    });
    api.layout(1000, 700);
    const local = hmuxStandaloneBinding("local-shell", "local-workspace");
    const transition = acceptRemoteHmuxAttachReceipt(
      beginRemoteHmuxPaneTransition(local, remoteShell.hostId, "create-1"),
      { createIdempotencyKey: "create-1", targetBinding: remoteShell },
    )!;
    const panel = api.addPanel({
      id: "bridge-pane",
      component: "terminal",
      params: {
        sessionId: remoteShell.sessionId,
        binding: remoteShell,
        remoteHmuxTransition: transition,
      },
    });
    // React panel props expose another facade over the registered Dockview.
    const containerApi = new Proxy(api, {});
    const props = () => {
      const props = panelProps(panel.params as TerminalPanelParams);
      dockviewRegistry.set("desktop-test", api);
      return { ...props, api: panel.api, containerApi };
    };
    const actual = await vi.importActual<
      typeof import("@/lib/workspace/dock/explicitDockviewCommit")
    >("@/lib/workspace/dock/explicitDockviewCommit");
    mocks.commitDockviewMutation.mockImplementation((input) =>
      actual.commitExplicitDockviewMutation(
        input as Parameters<typeof actual.commitExplicitDockviewMutation>[0],
      ),
    );
    const view = render(<TerminalPanel {...props()} />);
    try {
      mocks.resolveRemoteController.mockResolvedValue({
        session: managedMarker.target,
      });
      act(() => mocks.remoteManagedStartedHandler?.(managedMarker));
      await waitFor(() =>
        expect(panel.params?.sessionId).toBe(managedMarker.target.sessionId),
      );
      view.rerender(<TerminalPanel {...props()} />);
      act(() => mocks.hmuxExitHandler?.({ exitCode: 0, reason: "completed" }));
      expect(panel.params?.sessionId).toBe(remoteShell.sessionId);
      expect(panel.params?.remoteHmuxManagedReturn).toBeUndefined();
      view.rerender(<TerminalPanel {...props()} />);
      act(() => mocks.hmuxExitHandler?.({ exitCode: 0, reason: "completed" }));
      const saved = JSON.parse(JSON.stringify(api.toJSON())).panels[panel.id]
        .params;
      expect(saved).toEqual({
        sessionId: local.sessionId,
        binding: local,
        bindingLineage: {
          through: { sessionId: local.sessionId, workspaceId: local.workspaceId },
          sessions: [
            {
              sessionId: managedMarker.target.sessionId,
              workspaceId: managedMarker.target.workspaceId,
            },
            { sessionId: remoteShell.sessionId, workspaceId: remoteShell.workspaceId },
          ],
        },
      });
      expect(useStore.getState().layouts["desktop-test"]).toEqual(api.toJSON());
    } finally {
      view.unmount();
      api.dispose();
      container.remove();
    }
  });

  it("does not switch a pane replaced while the remote catalog is loading", async () => {
    let resolve!: (value: unknown) => void;
    mocks.resolveRemoteController.mockReturnValue(
      new Promise((done) => {
        resolve = done;
      }),
    );
    const update = vi.fn();
    const props = panelProps(
      { sessionId: remoteShell.sessionId, binding: remoteShell },
      update,
    );
    render(<TerminalPanel {...props} />);
    act(() => mocks.remoteManagedStartedHandler?.(managedMarker));
    expect(mocks.resolveRemoteController).toHaveBeenCalledOnce();
    props.containerApi.getPanel = vi.fn(() => undefined);
    await act(async () => {
      resolve({ session: managedMarker.target });
    });
    expect(update).not.toHaveBeenCalled();
  });

  it.each(["right", "below"] as const)(
    "reserves a launcher for body split %s without starting a terminal",
    (direction) => {
      const container = document.createElement("div");
      document.body.append(container);
      const api = createDockview(container, {
        createComponent: () => ({
          element: document.createElement("div"),
          init() {},
        }),
      });
      api.layout(1000, 700);
      const params = {
        sessionId: "split-source",
        cwd: "/initial",
        binding: hmuxStandaloneBinding("split-source", "split-workspace"),
      };
      const props = panelProps(params);
      const source = api.addPanel({
        id: props.api.id,
        component: "terminal",
        params,
      });
      useStore.setState({ sessionCwd: { "split-source": "/current directory" } });
      const view = render(<TerminalPanel {...props} containerApi={api} />);
      try {
        act(() => mocks.splitHandler?.(direction));
        expect(api.panels).toHaveLength(2);
        const launcher = api.panels.find((panel) => panel.id !== source.id)!;
        expect(launcher.toJSON().contentComponent).toBe("launcher");
        expect(launcher.params).toEqual({ cwd: "/current directory" });
        expect(launcher.group).not.toBe(source.group);
        expect(api.getPanel(source.id)).toBe(source);
        expect(mocks.startTerminal).not.toHaveBeenCalled();
      } finally {
        view.unmount();
        api.dispose();
        container.remove();
      }
    },
  );

  it("answers pane state while it is mounted and no terminal is", () => {
    const binding = hmuxStandaloneBinding("shell", "workspace");
    const props = panelProps({ sessionId: "shell", cwd: "/repo", binding });
    const view = render(<TerminalPanel {...props} />);
    expect(paneActionSnapshot(props.api.id)).toEqual({
      paneId: props.api.id,
      status: "detached",
      context: `pane=${props.api.id} session=shell cwd=/repo`,
      actions: [],
    });
    expect(mocks.attachRecovery?.context).toBe(
      paneActionSnapshot(props.api.id)?.context,
    );
    view.unmount();
    expect(paneActionSnapshot(props.api.id)).toBeUndefined();
  });

  it("renders the retirement notice instead of a terminal for a legacy binding", () => {
    const props = panelProps({
      sessionId: "legacy-session",
      cwd: "/repo",
      binding: legacyLocalBinding("legacy-session"),
    });
    const rendered = render(<TerminalPanel {...props} />);

    expect(rendered.queryByTestId("terminal")).toBeNull();
    expect(mocks.terminalBindings).toHaveLength(0);
    expect(rendered.getByTestId("retired-legacy-terminal")).toBeTruthy();
    // It can never show a terminal again, so it doesn't say one is detached.
    expect(paneActionSnapshot(props.api.id)).toBeUndefined();
  });

  it("persists the Host conversation identity for the next remote managed attachment", () => {
    const stopFence = {
      runnerPrincipal: "runner-user",
      runnerInstance: "runner-instance",
      channelEpoch: "7",
      hostInstanceId: "host-instance",
      terminalEpoch: "terminal-epoch",
    } as const;
    const binding = remoteHmuxManagedBinding(
      "remote-session",
      "remote-workspace",
      "remote-host",
      "bridge-nonce",
      "create-key",
      stopFence,
      "account-codex",
      ".dure/accounts/account-codex",
    );
    const params = {
      sessionId: binding.sessionId,
      binding,
    } satisfies TerminalPanelParams;
    const updateParameters = vi.fn();
    const view = render(
      <TerminalPanel {...panelProps(params, updateParameters)} />,
    );
    const identity = {
      sessionId: binding.sessionId,
      workspaceId: binding.workspaceId,
      ...stopFence,
      revision: "3",
      observedThroughOutputSeq: "42",
      providerId: "codex",
      conversationId: "conversation-123",
      source: "provider_event",
    } as const;

    expect(mocks.providerConversationIdentityHandler).toBeTypeOf("function");
    act(() => mocks.providerConversationIdentityHandler?.(identity, binding));

    const next = updateParameters.mock.calls[
      updateParameters.mock.calls.length - 1
    ]?.[0] as TerminalPanelParams;
    expect(next.binding).toEqual({
      ...binding,
      conversationIdentity: { schemaVersion: 1, ...identity },
    });
    expect(mocks.commitLayout).toHaveBeenCalledOnce();

    view.rerender(
      <TerminalPanel {...panelProps(next, updateParameters)} />,
    );
    expect(
      mocks.terminalBindings[mocks.terminalBindings.length - 1],
    ).toEqual(next.binding);
  });

  it.each(
    [
      hmuxStandaloneBinding("shell-1", "workspace-1"),
      hmuxManagedBinding("shell-1", "dure-local-shells-v1"),
    ].flatMap((binding) =>
      ["term:panel-under-test", "slot", "launcher:previous", "agent:previous"].map(
        (panelId) => ({ binding, panelId }),
      ),
    ),
  )("persists the Host working directory of a $binding.runtime shell at $panelId", ({ binding, panelId }) => {
    const params = {
      sessionId: binding.sessionId,
      binding,
    } satisfies TerminalPanelParams;
    const updateParameters = vi.fn();
    render(<TerminalPanel {...panelProps(params, updateParameters, panelId)} />);

    expect(mocks.workingDirectoryHandler).toBeTypeOf("function");
    act(() =>
      mocks.workingDirectoryHandler?.(
        {
          terminalEpoch: "terminal-1",
          observedThroughOutputSeq: "42",
          path: "/repo/HebbianIDE/.worktrees/task",
          source: "process_inspection",
        },
        binding,
      ),
    );

    expect(updateParameters).toHaveBeenCalledWith({
      ...params,
      cwd: "/repo/HebbianIDE/.worktrees/task",
    });
    expect(mocks.commitDockviewMutation).toHaveBeenCalledOnce();
  });

  it("ignores a retired attachment cwd after an imperative retarget before rerender", () => {
    const sourceBinding = hmuxStandaloneBinding(
      "standalone-source",
      "workspace-source",
    );
    const sourceParams = {
      sessionId: sourceBinding.sessionId,
      binding: sourceBinding,
    } satisfies TerminalPanelParams;
    const updateParameters = vi.fn();
    const props = panelProps(sourceParams, updateParameters);
    render(<TerminalPanel {...props} />);
    const staleWorkingDirectoryHandler = mocks.workingDirectoryHandler;
    const targetBinding = hmuxStandaloneBinding(
      "standalone-target",
      "workspace-target",
    );
    const targetParams = {
      sessionId: targetBinding.sessionId,
      binding: targetBinding,
    } satisfies TerminalPanelParams;

    act(() => props.api.updateParameters(targetParams));
    updateParameters.mockClear();
    mocks.commitDockviewMutation.mockClear();
    act(() =>
      staleWorkingDirectoryHandler?.(
        {
          terminalEpoch: "terminal-source",
          observedThroughOutputSeq: "43",
          path: "/repo/source",
          source: "process_inspection",
        },
        sourceBinding,
      ),
    );

    expect(props.containerApi.getPanel(props.api.id)?.params).toEqual(
      targetParams,
    );
    expect(updateParameters).not.toHaveBeenCalled();
    expect(mocks.commitDockviewMutation).not.toHaveBeenCalled();
  });

  it("leaves an idle terminal agent in its terminal until the person converts it", async () => {
    const sessionId = "standalone-claude";
    useStore.setState({
      projects: [
        {
          id: "project-1",
          name: "HebbianIDE",
          path: "/repo",
          kind: "local",
          isRepo: true,
        },
      ],
      sessionCwd: { [sessionId]: "/repo/worktree" },
      sessionAgent: { [sessionId]: "claude" },
      sessionAgentRuntimeState: {
        [sessionId]: {
          terminalEpoch: "terminal-1",
          revision: "4",
          observedThroughOutputSeq: "10",
          lifecycle: "running",
          activity: "waiting",
          attention: "none",
          source: "process_lifecycle",
        },
      },
    });

    render(
      <TerminalPanel
        {...panelProps({
          sessionId,
          cwd: "/repo/worktree",
          binding: hmuxStandaloneBinding(sessionId, "workspace-claude"),
        })}
      />,
    );
    await act(async () => {
      await Promise.resolve();
    });

    // Conversion ends the provider process and resumes its conversation in a
    // managed session, so only the explicit pane-header action starts it.
    expect(mocks.prepareConversion).not.toHaveBeenCalled();
    expect(mocks.commitConversion).not.toHaveBeenCalled();
  });

  it("routes explicit Hmux termination through the durable pane close journal", async () => {
    render(
      <TerminalPanel
        {...panelProps({
          sessionId: "standalone-session",
          binding: hmuxStandaloneBinding(
            "standalone-session",
            "workspace-1",
          ),
        })}
      />,
    );

    // onKill은 이제 닫기 가드(closePaneWithPinGuard)를 지나므로 비동기다.
    mocks.killHandler?.();

    await waitFor(() =>
      expect(mocks.closePanelById).toHaveBeenCalledWith(
        "term:panel-under-test",
        "desktop-test",
      ),
    );
  });

  it("closes a one-shot command pane only after a successful exit", () => {
    const successProps = panelProps({
      sessionId: "install-success",
      binding: hmuxStandaloneBinding("install-success", "workspace-success"),
      closeOnSuccess: true,
    });
    render(<TerminalPanel {...successProps} />);

    expect(successProps.api.close).not.toHaveBeenCalled();
    act(() => mocks.hmuxExitHandler?.({ exitCode: 0, reason: "completed" }));

    expect(successProps.api.close).toHaveBeenCalledOnce();
    // The opener's follow-up (a re-detection after an installer) hears it too.
    expect(mocks.reportCommandPaneExit).toHaveBeenCalledWith("install-success", {
      exitCode: 0,
      reason: "completed",
    });
  });

  it.each([
    { exitCode: 1, reason: "failed" },
    { exitCode: 130, reason: "interrupted" },
    { reason: "session_exited" },
  ])("keeps a non-successful command pane open for inspection: %j", (receipt) => {
    const failedProps = panelProps({
      sessionId: "install-failed",
      binding: hmuxStandaloneBinding("install-failed", "workspace-failed"),
      closeOnSuccess: true,
    });
    render(<TerminalPanel {...failedProps} />);

    act(() => mocks.hmuxExitHandler?.(receipt));

    expect(failedProps.api.close).not.toHaveBeenCalled();
    expect(mocks.reportCommandPaneExit).toHaveBeenCalledWith("install-failed", receipt);
  });

  it("keeps an ordinary terminal pane open after successful exit", () => {
    const props = panelProps({
      sessionId: "ordinary-terminal",
      binding: hmuxStandaloneBinding("ordinary-terminal", "workspace"),
    });
    render(<TerminalPanel {...props} />);
    act(() => mocks.hmuxExitHandler?.({ exitCode: 0, reason: "completed" }));
    expect(props.api.close).not.toHaveBeenCalled();
  });

  it.each([
    hmuxStandaloneBinding("ended-shell", "workspace"),
    hmuxManagedBinding("ended-shell", "dure-local-shells-v1"),
  ])("tells that a $runtime shell ended by itself", (binding) => {
    const { workspaceId } = binding;
    const key = hmuxSessionMetadataKey(workspaceId, "ended-shell");
    useStore.setState({
      hmuxSessionMetadata: hmuxSessionMetadataFixture({ sessionId: "ended-shell", workspaceId }),
    });
    render(<TerminalPanel {...panelProps({ sessionId: "ended-shell", binding })} />);
    // Closing, converting or upgrading a terminal makes its Host end it, and
    // an attach to a session that is long over says no exit code.
    act(() =>
      mocks.hmuxExitHandler?.({ exitCode: 1, reason: "provider terminated by Hmux Host; terminal output drain timed out" }),
    );
    act(() => mocks.hmuxExitHandler?.({ exitCode: 1, reason: "provider Job terminated by Host" }));
    act(() => mocks.hmuxExitHandler?.({ reason: "hmux_session_exited" }));
    // The person may have seen it end; showing its last lines again is no news.
    act(() => mocks.hmuxExitHandler?.({ exitCode: 3, reason: "provider exited with status 3", repeated: true }));
    expect(mocks.notifyTerminalEvent).not.toHaveBeenCalled();
    act(() => mocks.hmuxExitHandler?.({ exitCode: 3, reason: "provider exited with status 3" }));
    expect(mocks.notifyTerminalEvent.mock.calls).toEqual([
      ["ended-shell", "exited", "This terminal ended", "terminal-ended:ended-shell"],
    ]);
    // The header and the Spaces row read it from here.
    expect(useStore.getState().hmuxSessionMetadata[key]?.lifecycle).toBe("exited");
  });

  // A remote standalone shell is bound to its SSH host; its title must name
  // that host, not "local". On 2026-09-02 a shell on the WSL host jay-wsl
  // rendered as "local" in the pane header.
  it("titles a remote standalone shell by its SSH host", () => {
    useStore.setState({
      sshHosts: [
        {
          id: "host-1",
          name: "jay-wsl",
          host: "100.109.95.46",
          port: 2222,
          user: "hongj",
          auth: "auto",
        },
      ],
    });
    const props = panelProps({
      sessionId: "standalone_remote",
      cwd: "/home/hongj",
      binding: remoteHmuxStandaloneBinding(
        "standalone_remote",
        "workspace-remote",
        "host-1",
        "nonce-1",
      ),
    });
    render(<TerminalPanel {...props} />);
    expect(props.api.setTitle).toHaveBeenLastCalledWith("jay-wsl · hongj");
  });

  it("uses the live terminal title as the automatic Dockview title", () => {
    useStore.setState({
      sessionTitle: { "workspace-title": "Review authentication flow" },
    });
    const props = panelProps({
      sessionId: "workspace-title",
      cwd: "/Users/jwan/project",
      binding: hmuxStandaloneBinding("workspace-title", "workspace-title"),
    });

    render(<TerminalPanel {...props} />);

    expect(props.api.setTitle).toHaveBeenLastCalledWith(
      "Review authentication flow",
    );
  });
});

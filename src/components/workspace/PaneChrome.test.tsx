// @vitest-environment jsdom
import { AgentContextMenu } from "@/components/agents/AgentContextMenu";
import { Profiler, useRef } from "react";
import {
  act,
  cleanup,
  fireEvent,
  render,
  renderHook,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  DockviewReact,
  type DockviewApi,
  type IDockviewPanelHeaderProps,
  type IDockviewPanelProps,
} from "dockview-react";

vi.mock("@/lib/workspace/window/currentWindowFocus", () => ({
  currentWindowIsFocused: () => true,
  currentWindowIsInputReady: () => true,
  subscribeCurrentWindowInputReady: (listener: (ready: boolean) => void) => {
    listener(true);
    return () => {};
  },
}));

vi.mock("@/lib/ipc", () => ({
  hmux: { listSessions: vi.fn(async () => []) },
  invoke: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
/** Working is the shared status mark's green breathing dot. */
const WORKING_MARK = '[data-agent-tone="live"][data-agent-motion="breathe"]';
const clipboardMocks = vi.hoisted(() => ({ writeText: vi.fn() }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: clipboardMocks.writeText,
}));
const dialogMocks = vi.hoisted(() => ({ ask: vi.fn(), message: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => ({
  ask: dialogMocks.ask,
  message: dialogMocks.message,
}));
const windowMocks = vi.hoisted(() => ({
  openAgentSessionWindow: vi.fn(),
}));
const agentRemovalMocks = vi.hoisted(() => ({
  openAgentRemovalDialog: vi.fn(),
}));
const buildRehostMocks = vi.hoisted(() => ({
  rehostManagedBuild: vi.fn(async (): Promise<void> => undefined),
}));
const updateMocks = vi.hoisted(() => ({
  update: vi.fn(
    async (): Promise<AgentUpdateRowState> => ({ kind: "updated" }),
  ),
  /** What every agent's Host reads as, for the Update agents run. */
  host: {
    revision: "1",
    resting: { kind: "waiting", reason: "agent_working", message: "" },
  } as { revision: string; resting: AgentUpdateRowState },
  /** The run's wake on a Host report, while it watches. */
  wake: undefined as (() => void) | undefined,
}));
const toastMocks = vi.hoisted(() => ({ show: vi.fn(), error: vi.fn() }));
const refreshMocks = vi.hoisted(() => ({
  resumeExactManagedAgentPane: vi.fn(async (): Promise<void> => undefined),
}));
const permissionModeMocks = vi.hoisted(() => ({
  execute: vi.fn(async () => ({
    receipt: { targetMode: "skip_permissions" },
    presentation: "pending" as const,
  })),
  inspect: vi.fn(),
}));
const paneSignalMocks = vi.hoisted(() => ({
  requestManagedRecovery: vi.fn(),
}));
const workspaceRuntimeMocks = vi.hoisted(() => ({
  desktopId: undefined as string | undefined,
}));
const paneSplitMocks = vi.hoisted(() => ({
  openTerminalPanel: vi.fn(),
  openSplitLauncherPanel: vi.fn(),
}));
vi.mock("@/lib/workspace/window/windows", () => windowMocks);
vi.mock("@/lib/agents/agentRemovalDialog", () => agentRemovalMocks);
vi.mock("@/lib/sessions/managed/managedBuildRehostWorkflow", () =>
  buildRehostMocks,
);
vi.mock("@/lib/sessions/managed/managedExactConversationResume", () => refreshMocks);
vi.mock("@/lib/agents/agentUpdateBackend", () => ({
  agentUpdateBackend: {
    update: updateMocks.update,
    restartAnswered: vi.fn(),
    check: vi.fn(),
    startAgain: vi.fn(),
    host: () => updateMocks.host,
    asks: () => ({}),
    setAsk: vi.fn(),
    message: vi.fn(),
    focused: () => new Set(),
    watchHosts: (wake: () => void) => {
      updateMocks.wake = wake;
      return () => {
        updateMocks.wake = undefined;
      };
    },
    tick: () => () => {},
    now: () => 0,
  },
}));
vi.mock("@/lib/toast", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/toast")>()),
  showToast: toastMocks.show,
  showErrorToast: toastMocks.error,
}));
vi.mock("@/lib/sessions/managed/managedAgentRehost", async (importOriginal) => ({
  ...(await importOriginal<
    typeof import("@/lib/sessions/managed/managedAgentRehost")
  >()),
  inspectManagedAgentRehost: permissionModeMocks.inspect,
}));
vi.mock(
  "@/lib/sessions/managed/managedAgentPermissionModeRelaunch",
  async (importOriginal) => ({
    ...(await importOriginal<
      typeof import("@/lib/sessions/managed/managedAgentPermissionModeRelaunch")
    >()),
    executeManagedAgentPermissionModeRelaunch: permissionModeMocks.execute,
  }),
);
vi.mock("@/lib/workspace/pane/paneMenuSignals", async (importOriginal) => ({
  ...(await importOriginal<
    typeof import("@/lib/workspace/pane/paneMenuSignals")
  >()),
  requestManagedRecovery: paneSignalMocks.requestManagedRecovery,
}));
vi.mock("@/components/workspace/WorkspaceRuntimeContext", async (importOriginal) => ({
  ...(await importOriginal<
    typeof import("@/components/workspace/WorkspaceRuntimeContext")
  >()),
  useWorkspaceRuntimeDesktopId: () => workspaceRuntimeMocks.desktopId,
}));
vi.mock("@/lib/workspace/pane/paneSplit", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/workspace/pane/paneSplit")>()),
  openSplitLauncherPanel: paneSplitMocks.openSplitLauncherPanel,
}));
vi.mock("@/lib/workspace/dock/terminalOpen", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/workspace/dock/terminalOpen")>()),
  openTerminalPanel: paneSplitMocks.openTerminalPanel,
}));

import { WorkspaceRuntimeProvider } from "@/components/workspace/WorkspaceRuntimeContext";
import { TerminalPresentationRoleStore } from "@/lib/terminal/presentation/terminalPresentationRoleStore";
import { PaneChrome } from "@/components/workspace/PaneChrome";
import { usePaneInputFocus } from "@/components/workspace/usePaneInputFocus";
import { PaneRehostBoundary } from "@/components/workspace/PaneRehostBoundary";
import { ManagedAgentRecoveryBar } from "@/components/sessions/ManagedAgentRecoveryBar";
import { OVERFLOW_REVEAL_DELAY_MS } from "@/components/ui/overflow-reveal-text";
import { useStructuredTerminalPaneHealth } from "@/components/terminal/structured/useStructuredTerminalPaneHealth";
import type { HmuxSessionSummary } from "@/lib/ipc";
import { installAgentAttentionWatch } from "@/lib/agents/agentAttentionWatch";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { publishConversationTitle } from "@/lib/agents/chat/conversationPresentationState";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { beginManagedCredentialSwitchTransition } from "@/lib/sessions/managed/managedCredentialSwitchTransition";
import {
  clearSpacesPaneHover,
  setSpacesPaneHover,
  spacesPaneHoverKey,
} from "@/lib/spaces/spacesPaneHover";
import {
  clearHmuxPaneHealth,
  getHmuxPaneHealth,
  publishHmuxPaneHealthObservation,
} from "@/lib/terminal/hmuxPaneHealthStore";
import {
  invokePaneAction,
  paneActionSnapshot,
  registerPaneActions,
} from "@/lib/workspace/pane/paneActionRegistry";
import {
  hmuxLocalBinding,
  hmuxManagedBinding,
  hmuxStandaloneBinding,
  remoteHmuxManagedBinding,
  remoteHmuxStandaloneBinding,
	type TerminalPaneBindingV1,
} from "@/lib/terminal/terminalBinding";
import type { HmuxPaneHealth } from "@/lib/terminal/terminalHealth";
import type { AgentUpdateRowState } from "@/lib/agents/agentUpdate";
import {
  getAgentUpdateRun,
  isAgentUpdateRunning,
  resetAgentUpdateRunForTest,
} from "@/lib/agents/agentUpdateRun";
import { t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { shareFileAtPointer } from "@/lib/platform/share";
import { addPanePreservingSizes } from "@/lib/workspace/pane/paneMutationSizing";
import { useAgentHostBuildStore } from "@/lib/agents/agentHostBuildRead";
import { useStore } from "@/store";
import {
  agentFixture,
  hmuxSessionMetadataFixture,
  stopFenceFixture,
} from "@/test/agentFixtures";
import { seedAgentHostBuild } from "@/test/agentHostBuildFixtures";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import type { Agent } from "@/types";
import { hoverHint } from "@/test/tooltip";

vi.mock("@/lib/platform/share", () => ({ shareFileAtPointer: vi.fn() }));

const legacySshBinding = (sessionId: string, hostId: string) =>
  ({
    schemaVersion: 1,
    runtime: "legacy_ssh_session_v1",
    source: "ssh",
    hostId,
    sessionId,
  }) as unknown as TerminalPaneBindingV1;

function paneProps(
  id: string,
  params: Record<string, unknown>,
  component = id.startsWith("agent:") ? "agent" : id.startsWith("ssh:") ? "ssh" : "terminal",
): IDockviewPanelHeaderProps {
  return {
    api: {
      id,
      component,
      title: id,
      isGroupActive: true,
      close: vi.fn(),
      group: { api: { onDidActiveChange: () => ({ dispose() {} }) } },
      onDidGroupChange: () => ({ dispose() {} }),
      onDidTitleChange: () => ({ dispose() {} }),
    },
    containerApi: {},
    params,
  } as unknown as IDockviewPanelHeaderProps;
}

/** Builds an Agent fixture; unspecified fields follow id-derived defaults. */
function makeAgent(overrides: Partial<Agent> & Pick<Agent, "id">): Agent {
  const { id } = overrides;
  return agentFixture({
    name: id,
    worktreePath: `/repo/.worktrees/${id}`,
    branch: id,
    sessionId: `${id}-session`,
    ...overrides,
  });
}

/** Local managed Agent shared by the rehost workflow tests. */
function localRehostAgent(
  binding: NonNullable<Agent["runtimeBinding"]> & { sessionId: string },
  overrides: Partial<Agent> = {},
): Agent {
  return makeAgent({
    id: "local-agent",
    worktreePath: "/repo",
    branch: "main",
    sessionId: binding.sessionId,
    conversationId: "conversation-1",
    runtimeBinding: binding,
    ...overrides,
  });
}

/** A local Agent whose Host runs Dure 0.2.142 while 0.2.151 is installed:
 * its pane offers Update to 0.2.151, Update agents' guarded restart. */
function olderLocalAgent(
  binding: ReturnType<typeof hmuxManagedBinding>,
  overrides: Partial<Agent> = {},
): Agent {
  const agent = localRehostAgent(binding, {
    projectId: "project-local",
    ...overrides,
  });
  useBackendCompatibilityStore.setState({
    localBackend: {
      profileId: "local",
      remote: null,
      kind: "current",
      version: "0.2.151",
    },
  });
  useStore.setState({
    agents: [agent],
    projects: [localProject("project-local", "Project", "/repo")],
    hmuxSessionMetadata: hmuxSessionMetadataFixture({
      sessionId: binding.sessionId,
      workspaceId: binding.workspaceId,
      sessionName: "codex-1",
      terminalEpoch: "1",
    }),
  });
  seedAgentHostBuild(agent, "0.2.142");
  return agent;
}

const UPDATE_ITEM = "Dure 0.2.151 버전으로 업데이트";

/** Remote SSH managed Agent shared by the rehost workflow tests. */
function remoteRehostAgent(
  binding: NonNullable<Agent["runtimeBinding"]> & { sessionId: string },
): Agent {
  return makeAgent({
    id: "remote-agent",
    projectId: "project-remote",
    worktreePath: "/srv/repo",
    branch: "main",
    sessionId: binding.sessionId,
    sessionKind: "ssh",
    conversationId: "conversation-1",
    runtimeBinding: binding,
  });
}

function localProject(id: string, name: string, path: string) {
  return { id, name, path, kind: "local" as const, isRepo: true };
}

/** Minimal legacy standalone binding — intentionally no schemaVersion/source/hostId. */
function bareStandaloneBinding(sessionId: string, workspaceId: string) {
  return { runtime: "hmux_standalone_v1", sessionId, workspaceId };
}

function renderPane(id: string, params: Record<string, unknown>) {
  return render(<><PaneChrome {...paneProps(id, params)} /><PaneRehostBoundary pane={paneProps(id, params).api}><div data-testid="retained-pane" /></PaneRehostBoundary></>);
}

function renderAgentPane(agent: Agent, params: Record<string, unknown> = {}) {
  return renderPane(`agent:${agent.id}`, { agentRef: { agentId: agent.id }, ...params });
}

const testPaneHealthIds = new Set<string>();

function clearTestPaneHealth(): void {
  for (const paneHealthId of testPaneHealthIds) {
    clearHmuxPaneHealth(paneHealthId);
  }
  testPaneHealthIds.clear();
}

function seedTestPaneHealth(
  paneHealthId: string,
  health: HmuxPaneHealth,
): void {
  clearHmuxPaneHealth(paneHealthId);
  testPaneHealthIds.add(paneHealthId);
  const publish = (
    observation: Parameters<typeof publishHmuxPaneHealthObservation>[1],
  ) =>
    publishHmuxPaneHealthObservation(paneHealthId, observation, health.updatedAt);
  const terminalEpoch =
    health.terminalEpoch ??
    (health.receivedSequence || health.presentedSequence
      ? "test-terminal-epoch"
      : undefined);
  if (terminalEpoch) {
    publish({
      kind: "frame_received",
      terminalEpoch,
      sequence: health.receivedSequence ?? health.presentedSequence ?? "0",
    });
    if (health.presentedSequence) {
      publish({
        kind: "frame_presented",
        terminalEpoch,
        sequence: health.presentedSequence,
      });
    }
  }
  if (
    health.state === "connecting" ||
    health.state === "recovering" ||
    health.state === "error"
  ) {
    publish({
      kind: "connection",
      state: health.state,
      reason: health.reason,
    });
  }
}

/** Opens the pane dropdown menu through its trigger button. */
function openPaneMenu() {
  fireEvent.pointerDown(screen.getByLabelText("Pane 메뉴"), {
    button: 0,
    ctrlKey: false,
  });
}

/** Opens the pane menu and resolves its rehost menu item. */
async function findUpdateMenuItem() {
  openPaneMenu();
  return await screen.findByRole("menuitem", { name: UPDATE_ITEM });
}

async function findRehostMenuItem(terminal = false) {
  openPaneMenu();
  return await screen.findByRole("menuitem", { name: terminal ? /^터미널 다시 시작\s*실행 중인 프로그램을 중단합니다\.$/ : /^지금 다시 시작/ });
}

beforeEach(() => {
  useAgentHostBuildStore.setState({ backends: {} });
  clearTestPaneHealth();
  workspaceRuntimeMocks.desktopId = undefined;
  paneSplitMocks.openTerminalPanel.mockClear();
  paneSplitMocks.openSplitLauncherPanel.mockClear();
  clipboardMocks.writeText.mockResolvedValue(undefined);
  dialogMocks.ask.mockResolvedValue(true);
  clearSpacesPaneHover();
  useAgentAttention.setState({
    displayStates: {},
    episodes: {},
    turns: {},
    readMarks: {},
    watchedFinishes: {},
  });
  useStore.setState({
    agents: [],
    agentActivity: {},
    hmuxSessionMetadata: {},
    sessionTitle: {},
    sessionCwd: {},
    sessionAgent: {},
    sessionAgentRuntimeState: {},
    projects: [],
  });
});

afterEach(() => {
  cleanup();
  clearTestPaneHealth();
  clearSpacesPaneHover();
  vi.unstubAllGlobals();
  vi.clearAllMocks();
  useBackendCompatibilityStore.setState({ localBackend: null, backends: [], profiles: [] });
  resetAgentUpdateRunForTest();
  updateMocks.update.mockReset();
  updateMocks.update.mockResolvedValue({ kind: "updated" });
  updateMocks.host = {
    revision: "1",
    resting: { kind: "waiting", reason: "agent_working", message: "" },
  };
  updateMocks.wake = undefined;
});

/** A running Host snapshot with the given activity, for terminal pane rows. */
const terminalRuntime = (activity: "working" | "waiting") => ({
  terminalEpoch: "epoch-1",
  revision: "1",
  observedThroughOutputSeq: "1",
  lifecycle: "running" as const,
  activity,
  attention: "none" as const,
  source: "process_lifecycle" as const,
});

describe("PaneChrome", () => {
  it("updates file actions when Dockview replaces content in the same historical slot", async () => {
    workspaceRuntimeMocks.desktopId = "file-space";
    setDesktopPlatform("macos");
    let dock!: DockviewApi;
    render(<DockviewReact components={{ fileviewer: () => null, terminal: () => null }} defaultTabComponent={PaneChrome} onReady={({ api }) => { dock = api; }} />);
    act(() => {
      dock.layout(900, 600);
      dock.addPanel({ id: "file:historical", component: "fileviewer", params: { path: "/before", source: "local" } });
    });
    openPaneMenu();
    fireEvent.click(await screen.findByRole("menuitem", { name: t("common.share") }));
    expect(shareFileAtPointer).toHaveBeenLastCalledWith("/before");
    act(() => {
      addPanePreservingSizes(dock, { id: "unused-new-id", component: "terminal", params: { path: "/before", source: "local" }, replacement: dock.getPanel("file:historical")!.api });
    });
    openPaneMenu();
    await screen.findByRole("menu");
    expect(screen.queryByRole("menuitem", { name: (name) => name.startsWith(t("workspace.paneMenu.hide")) })).toBeNull();
    expect(screen.queryByRole("menuitem", { name: t("common.share") })).toBeNull();
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    act(() => {
      addPanePreservingSizes(dock, { id: "another-unused-id", component: "fileviewer", params: { path: "/after", source: "local" }, replacement: dock.getPanel("file:historical")!.api });
    });
    openPaneMenu();
    fireEvent.click(await screen.findByRole("menuitem", { name: t("common.share") }));
    expect(shareFileAtPointer).toHaveBeenLastCalledWith("/after");
    expect(shareFileAtPointer).toHaveBeenCalledTimes(2);
    expect(dock.panels.map((pane) => pane.id)).toEqual(["file:historical"]);
  });

  it.each(["pane-file-view", "agent:previous", "file:historical"])(
    "offers file actions for the current file content in %s",
    async (id) => {
      workspaceRuntimeMocks.desktopId = "file-space";
      setDesktopPlatform("macos");
      render(<PaneChrome {...paneProps(id, { path: "/repo/current.txt", source: "local" }, "fileviewer")} />);
      openPaneMenu();
      expect(await screen.findByRole("menuitem", { name: (name) => name.startsWith(t("workspace.paneMenu.hide")) })).toBeTruthy();
      fireEvent.click(screen.getByRole("menuitem", { name: t("common.share") }));
      expect(shareFileAtPointer).toHaveBeenCalledExactlyOnceWith("/repo/current.txt");
    },
  );

  it.each([
    { component: "terminal", params: { path: "/repo/old.txt", source: "local" } },
    { component: "fileviewer", params: { path: "/repo/old.txt", source: "unknown" } },
    { component: "fileviewer", params: { path: "/repo/old.txt", source: "local", hostId: 7 } },
  ])("does not infer file actions from a historical ID with $component content and $params", async ({ component, params }) => {
    workspaceRuntimeMocks.desktopId = "file-space";
    setDesktopPlatform("macos");
    render(<PaneChrome {...paneProps("file:historical", params, component)} />);
    openPaneMenu();
    await screen.findByRole("menu");
    expect(screen.queryByRole("menuitem", { name: (name) => name.startsWith(t("workspace.paneMenu.hide")) })).toBeNull();
    expect(screen.queryByRole("menuitem", { name: t("common.share") })).toBeNull();
    expect(shareFileAtPointer).not.toHaveBeenCalled();
  });

  it.each(["slot", "agent:previous", "launcher:previous"])(
    "follows current Agent content in the same Dockview header %s",
    async (id) => {
      const current = makeAgent({ id: "current", displayName: "Current Agent" });
      const other = makeAgent({ id: "other", displayName: "Other Agent" });
      useStore.setState({ agents: [current, other, makeAgent({ id: "previous", displayName: "Previous Agent" })] });
      let dock!: DockviewApi;
      const view = render(<DockviewReact components={{ agent: () => null }} defaultTabComponent={PaneChrome} onReady={({ api }) => { dock = api; }} />);
      act(() => {
        dock.layout(900, 600);
        dock.addPanel({ id, component: "agent", params: { agentRef: { agentId: current.id } } });
      });
      const panel = dock.getPanel(id)!;
      const title = () => panel.group.element.querySelector("[data-pane-title]")?.textContent;
      await waitFor(() => expect(title()).toBe("Current Agent"));
      act(() => panel.api.updateParameters({ agentRef: { agentId: other.id } }));
      await waitFor(() => expect(title()).toBe("Other Agent"));
      expect(dock.getPanel(id)).toBe(panel);
      act(() => panel.api.updateParameters({ agentRef: null }));
      await waitFor(() => expect(title()).not.toBe("Other Agent"));
      expect(title()).not.toBe("Previous Agent");
      expect(dock.getPanel(id)).toBe(panel);
      view.unmount();
    },
  );
  it("hands a header click to its input without stealing toolbar focus", async () => {
    function Content({ api }: IDockviewPanelProps) {
      const inputRef = useRef<HTMLTextAreaElement>(null);
      usePaneInputFocus({ paneApi: api, inputRef, inputReady: true });
      return <textarea ref={inputRef} aria-label={`${api.id} input`} />;
    }
    let dock!: DockviewApi;
    render(
      <DockviewReact
        components={{ content: Content }}
        defaultTabComponent={PaneChrome}
        onReady={({ api }) => { dock = api; }}
      />,
    );
    act(() => {
      dock.layout(800, 500);
      dock.addPanel({ id: "term:click-left", component: "content" });
      dock.addPanel({
        id: "term:click-right", component: "content",
        position: { referencePanel: "term:click-left", direction: "right" },
      });
    });
    const left = dock.getPanel("term:click-left")!;
    const input = await screen.findByRole("textbox", { name: "term:click-left input" });
    const otherInput = screen.getByRole("textbox", { name: "term:click-right input" });
    const title = left.group.element.querySelector<HTMLElement>("[data-pane-title]")!;
    const tab = title.closest<HTMLElement>("[role='tab']")!;
    otherInput.focus();
    fireEvent.pointerDown(title, { button: 0 });
    // WebKit's native tab press focuses the tab before React receives click.
    tab.focus();
    fireEvent.click(title);
    expect(dock.activePanel?.id).toBe(left.id);
    expect(document.activeElement).toBe(input);

    const toolbarButton = left.group.element.querySelector<HTMLButtonElement>(
      ".pane-chrome button[aria-haspopup='menu']",
    )!;
    expect(toolbarButton).not.toBeNull();
    toolbarButton.focus();
    fireEvent.click(toolbarButton);
    expect(document.activeElement).not.toBe(input);
  });

  it("maximizes a grid pane over the layout from its header and restores it", () => {
    let dock!: DockviewApi;
    render(
      <DockviewReact
        components={{ content: () => null }}
        defaultTabComponent={PaneChrome}
        onReady={({ api }) => { dock = api; }}
      />,
    );
    act(() => {
      dock.layout(800, 500);
      dock.addPanel({ id: "term:max-left", component: "content" });
      dock.addPanel({
        id: "term:max-right", component: "content",
        position: { referencePanel: "term:max-left", direction: "right" },
      });
      dock.addPanel({
        id: "term:max-floating", component: "content",
        floating: { width: 200, height: 150 },
      });
    });
    const left = dock.getPanel("term:max-left")!;
    const header = within(left.group.element);

    fireEvent.click(header.getByRole("button", { name: t("workspace.pane.maximize") }));
    expect(left.api.isMaximized()).toBe(true);
    expect(dock.activePanel?.id).toBe(left.id);
    const restore = header.getByRole("button", { name: t("workspace.pane.restore") });
    expect(restore.getAttribute("aria-pressed")).toBe("true");

    fireEvent.click(restore);
    expect(dock.hasMaximizedGroup()).toBe(false);
    expect(header.getByRole("button", { name: t("workspace.pane.maximize") })).toBeTruthy();
    expect(
      within(dock.getPanel("term:max-floating")!.group.element).queryByRole(
        "button",
        { name: t("workspace.pane.maximize") },
      ),
    ).toBeNull();
  });

  it("follows Host agent identity through the canonical pane binding", () => {
    const sessionId = "term-runtime-agent";
    const binding = hmuxManagedBinding(sessionId, "dure-local-shells-v1");
    const { container } = renderPane(`term:${sessionId}`, {
      binding,
      cwd: "/repo/.worktrees/uiux-test-claude",
    });
    const pane = container.querySelector(".pane-chrome");

    act(() => {
      useStore.setState({ sessionAgent: { [sessionId]: "claude" } });
    });
    expect(screen.getByText("Claude Code · uiux-test-claude")).toBeTruthy();
    expect(container.querySelector(".pane-chrome")).toBe(pane);

    act(() => {
      useStore.setState({ sessionAgent: { [sessionId]: null } });
    });
    expect(screen.queryByText("Claude Code · uiux-test-claude")).toBeNull();
    expect(screen.getByText(`term:${sessionId}`)).toBeTruthy();
    expect(container.querySelector(".pane-chrome")).toBe(pane);
  });

  it("keeps responsive action tiers out of the JavaScript resize hot path", () => {
    const observe = vi.fn();
    vi.stubGlobal(
      "ResizeObserver",
      class {
        observe = observe;
        disconnect() {}
        unobserve() {}
      },
    );

    const { container } = renderPane("term:resize", { sessionId: "resize" });

    expect(observe).not.toHaveBeenCalled();
    expect(container.querySelector(".pane-chrome")?.classList).toContain(
      "@container/pane-chrome",
    );
  });

  it(
    "opens the Hmux agent large-session view",
    () => {
      const binding = hmuxManagedBinding("session-1", "workspace-1");
      const agent = makeAgent({
        id: "large-session",
        displayName: "UI polish",
        sessionId: "session-1",
        runtimeBinding: binding,
      });
      useStore.setState({ agents: [agent] });
      renderAgentPane(agent, { binding, sessionId: agent.sessionId });

      const expand = screen.getByRole("button", { name: /Codex/ });
      fireEvent.click(expand);
      expect(windowMocks.openAgentSessionWindow).toHaveBeenCalledWith(
        agent.id,
        "UI polish",
        "detached:agent:large-session",
      );
    },
  );

  it("offers a Chat Agent's large window without a terminal binding", () => {
    const interactionProfile = {
      schemaVersion: 1,
      kind: "structured_protocol",
      backendProfileId: "local",
      interactionSessionId: "interaction-1",
    } as const;
    const agent = makeAgent({
      id: "large-chat",
      provider: "claude",
      displayName: "Chat polish",
      runtimeBinding: undefined,
      interactionProfile,
    });
    useStore.setState({ agents: [agent] });
    renderAgentPane(agent);

    fireEvent.click(screen.getByRole("button", { name: /Claude/ }));
    expect(windowMocks.openAgentSessionWindow).toHaveBeenCalledWith(
      agent.id,
      "Chat polish",
      "detached:agent:large-chat",
    );
  });

  it("does not offer the large window for a record that names two runtimes", () => {
    const binding = hmuxManagedBinding("session-1", "workspace-1");
    const agent = makeAgent({
      id: "large-contradiction",
      provider: "claude",
      sessionId: "session-1",
      runtimeBinding: binding,
      interactionProfile: {
        schemaVersion: 1,
        kind: "structured_protocol",
        backendProfileId: "local",
        interactionSessionId: "interaction-1",
      },
    });
    useStore.setState({ agents: [agent] });
    const { container } = renderAgentPane(agent, {
      binding,
      sessionId: agent.sessionId,
    });

    expect(container.querySelector("[data-pane-window-action]")).toBeNull();
  });

  it.each([false, true])("projects active=%s onto the large-session action", (isGroupActive) => {
    const binding = hmuxManagedBinding("session-hover", "workspace-hover");
    const agent = makeAgent({
      id: "large-session-hover",
      sessionId: "session-hover",
      runtimeBinding: binding,
    });
    useStore.setState({ agents: [agent] });
    const props = paneProps(`agent:${agent.id}`, {
      agentRef: { agentId: agent.id },
      agentId: agent.id,
      binding,
      sessionId: agent.sessionId,
    });
    Object.assign(props.api, { isGroupActive });
    render(<PaneChrome {...props} />);

    const expand = screen.getByRole("button", { name: /Codex/ });
    expect(expand.hasAttribute("data-pane-window-action-active")).toBe(isGroupActive);
  });

  it("prefers the resolved attention state over stale heuristic activity", () => {
    const agent = makeAgent({ id: "pixel", provider: "claude" });
    useStore.setState({
      agents: [agent],
      agentActivity: { [agent.id]: "working" },
    });
    useAgentAttention.setState({
      displayStates: { [agent.id]: "blocked" },
      episodes: { [agent.id]: 1 },
    });

    const { container } = renderAgentPane(agent);

    expect(container.querySelector('[data-agent-tone="attention"]')).toBeTruthy();
    expect(container.querySelector('[data-agent-tone="live"]')).toBeNull();
  });

  it("shows the attention dot (not red) when stopped at a usage limit, keeping red for real failures (#4724)", () => {
    const agent = makeAgent({ id: "limit-pane", provider: "claude" });
    useStore.setState({ agents: [agent], agentActivity: { [agent.id]: "waiting" } });
    useAgentAttention.setState({ displayStates: { [agent.id]: "limit" } });

    const { container, rerender } = renderAgentPane(agent);
    const dot = () => container.querySelector(".agent-status-dot");
    expect(dot()?.getAttribute("data-agent-tone")).toBe("attention");
    expect(dot()?.getAttribute("aria-label")).toBe(t("agents.status.limitReached"));

    act(() => useAgentAttention.setState({ displayStates: { [agent.id]: "error" } }));
    rerender(
      <PaneChrome
        {...paneProps(`agent:${agent.id}`, {
          agentRef: { agentId: agent.id },
          agentId: agent.id,
          sessionId: agent.sessionId,
        })}
      />,
    );
    expect(dot()?.getAttribute("data-agent-tone")).toBe("danger");
    expect(dot()?.getAttribute("aria-label")).toBe(t("agents.status.error"));
  });

  it("shows a working mark for manual compaction without changing the waiting state", () => {
    const agent = makeAgent({ id: "manual" });
    useStore.setState({ agents: [agent], agentActivity: { [agent.id]: "waiting" } });
    const { container } = renderAgentPane(agent);
    const mark = () => container.querySelector(WORKING_MARK);
    expect(mark()).toBeNull();
    const show = (since?: number) => act(() => useStore.setState({
      sessionAgentRuntimeState: {
        [agent.sessionId]: { ...terminalRuntime("waiting"), compactingSinceUnixMs: since },
      },
    }));
    show(Date.now());
    expect(mark()).toBeTruthy();
    expect(useStore.getState().agentActivity[agent.id]).toBe("waiting");
    show();
    expect(mark()).toBeNull();
  });

  it("keeps an exact managed Host working state across hydration and a stale exit", () => {
    const sessionId = "managed-live-session";
    const workspaceId = "managed-live-workspace";
    const binding = hmuxManagedBinding(sessionId, workspaceId);
    const agent = makeAgent({
      id: "managed-live-agent",
      branch: "agent/managed-live-agent",
      sessionId,
      runtimeBinding: binding,
    });
    useStore.setState({
      agents: [agent],
      agentActivity: {},
      hmuxSessionMetadata: {
        [hmuxSessionMetadataKey(workspaceId, sessionId)]: {
          sessionId,
          workspaceId,
          sessionClass: "managed",
          lifecycle: "ready",
          manifestLifecycle: "ready",
          health: "current_healthy",
          inputAllowed: true,
          hostProcessAlive: true,
          terminalEpoch: "terminal-live",
          outputSeq: "9",
          capabilities: [],
        },
      },
      sessionAgentRuntimeState: {
        [sessionId]: {
          terminalEpoch: "terminal-live",
          revision: "9",
          observedThroughOutputSeq: "9",
          lifecycle: "running",
          activity: "working",
          attention: "none",
          source: "provider_event",
        },
      },
    });
    const stopWatch = installAgentAttentionWatch();
    try {
      const { container } = renderAgentPane(agent, { binding });

      // Working is the green breathing badge on the glyph slot, not a dot
      // after the label (owner decision 2026-09-03); the logo keeps the slot.
      expect(container.querySelector(WORKING_MARK)).toBeTruthy();
      expect(container.querySelector(".dure-loader")).toBeNull();

      act(() => useStore.getState().setAgentActivity(agent.id, "working"));
      act(() => useStore.getState().setAgentActivity(agent.id, "exited"));
      expect(container.querySelector(WORKING_MARK)).toBeTruthy();

      act(() =>
        useStore.getState().setSessionAgentRuntimeState(sessionId, {
          terminalEpoch: "terminal-live",
          revision: "10",
          observedThroughOutputSeq: "9",
          lifecycle: "exited",
          activity: "waiting",
          attention: "none",
          source: "process_lifecycle",
        }),
      );
      expect(screen.getAllByLabelText("종료됨")).not.toHaveLength(0);
      expect(container.querySelector(WORKING_MARK)).toBeNull();
    } finally {
      stopWatch();
    }
  });

  it("keeps an alive managed Host waiting until semantic activity arrives", () => {
    const sessionId = "managed-live-without-semantic-state";
    const workspaceId = "managed-live-workspace";
    const stopFence = {
      runnerPrincipal: "local-user",
      runnerInstance: "runner-live",
      channelEpoch: "1",
      hostInstanceId: "host-live",
      terminalEpoch: "terminal-live",
    };
    const binding = hmuxManagedBinding(
      sessionId,
      workspaceId,
      undefined,
      undefined,
      stopFence,
    );
    const agent = makeAgent({
      id: "managed-live-without-semantic-state-agent",
      branch: "agent/managed-live-without-semantic-state-agent",
      sessionId,
      runtimeBinding: binding,
    });
    const liveSession: HmuxSessionSummary = {
      sessionId,
      workspaceId,
      sessionClass: "managed",
      lifecycle: "ready",
      manifestLifecycle: "ready",
      health: "current_healthy",
      inputAllowed: true,
      hostProcessAlive: true,
      terminalEpoch: stopFence.terminalEpoch,
      stopFence,
      outputSeq: "0",
      capabilities: [],
    };
    useStore.setState({
      agents: [agent],
      agentActivity: { [agent.id]: "connecting" },
      hmuxSessionMetadata: {
        [hmuxSessionMetadataKey(workspaceId, sessionId)]: liveSession,
      },
      sessionAgentRuntimeState: {},
    });
    const stopWatch = installAgentAttentionWatch();
    try {
      const { container } = renderAgentPane(agent, { binding });

      // No working claim without semantic evidence: no breathing badge, and
      // waiting is the ordinary resting state, so no badge either (owner
      // decision 2026-09-03).
      expect(container.querySelector(WORKING_MARK)).toBeNull();
      expect(screen.queryByLabelText("응답 대기")).toBeNull();

      act(() => useStore.getState().setAgentActivity(agent.id, "exited"));
      expect(container.querySelector(WORKING_MARK)).toBeNull();
      expect(screen.queryByLabelText("응답 대기")).toBeNull();

      act(() =>
        useStore.getState().setHmuxSessionMetadata({
          ...liveSession,
          lifecycle: "exited",
          manifestLifecycle: "exited",
          health: "exited",
          hostProcessAlive: false,
        }),
      );
      expect(screen.getAllByLabelText("종료됨")).not.toHaveLength(0);
      expect(container.querySelector(WORKING_MARK)).toBeNull();
    } finally {
      stopWatch();
    }
  });

  it("renders ordinary input_required as input waiting in the accent, named apart from approval", () => {
    const agent = makeAgent({ id: "task-tracking" });
    useStore.setState({
      agents: [agent],
      agentActivity: { [agent.id]: "waiting" },
    });
    useAgentAttention.setState({
      displayStates: { [agent.id]: "input" },
      episodes: { [agent.id]: 1 },
    });

    const { container } = renderAgentPane(agent);

    // The state badge on the glyph carries the title once; the former
    // wrapper span that repeated it went with the trailing dot (2026-09-03).
    expect(screen.getAllByLabelText("입력 대기")).toHaveLength(1);
    expect(screen.queryByLabelText("승인 필요")).toBeNull();
    expect(container.querySelector('[data-agent-tone="attention"]')).toBeTruthy();
  });

  it("offers agent deletion from an agent pane menu and opens its confirmation", async () => {
    const agent = makeAgent({ id: "delete-me", sessionId: "delete-session" });
    useStore.setState({
      agents: [agent],
      agentActivity: { [agent.id]: "waiting" },
      projects: [localProject("project-1", "Project", "/repo")],
    });
    renderAgentPane(agent);

    openPaneMenu();
    const remove = await screen.findByRole("menuitem", { name: /에이전트 삭제/ });
    expect(remove.getAttribute("data-variant")).toBe("destructive");
    expect(remove.textContent).toContain("워크트리 삭제 선택 가능");
    fireEvent.click(remove);

    await waitFor(() =>
      expect(agentRemovalMocks.openAgentRemovalDialog).toHaveBeenCalledWith(agent),
    );
  });

  it("does not offer agent deletion from a terminal pane menu", async () => {
    renderPane("term:shell", { sessionId: "shell", cwd: "/repo" });

    openPaneMenu();
    await screen.findByRole("menu");
    expect(screen.queryByRole("menuitem", { name: "에이전트 삭제" })).toBeNull();
  });

  it("opens detailed pane information from the pane menu", async () => {
    const binding = hmuxManagedBinding("session-info", "workspace-info");
    const agent = makeAgent({
      id: "pane-info",
      displayName: "Pane diagnostics",
      projectId: "project-info",
      branch: "agent/pane-info",
      sessionId: "session-info",
      runtimeBinding: binding,
      conversationId: "conversation-info",
    });
    useStore.setState({
      agents: [agent],
      projects: [localProject("project-info", "HebbianIDE", "/repo")],
      hmuxSessionMetadata: hmuxSessionMetadataFixture({
        sessionId: "session-info",
        sessionName: "hmux-info",
        workspaceId: "workspace-info",
        hostBuildVersion: "2026.08.09",
        terminalEpoch: "epoch-info",
        outputSeq: "42",
        capabilities: ["terminal_io_v1"],
      }),
    });
    seedTestPaneHealth("detached:agent:pane-info", {
      state: "live",
      terminalEpoch: "epoch-info",
      receivedSequence: "42",
      presentedSequence: "42",
      updatedAt: 1_754_729_600_000,
    });
    renderAgentPane(agent);

    openPaneMenu();
    expect(
      await screen.findByRole("menuitem", { name: "최근 작업" }),
    ).toBeTruthy();
    expect(screen.queryByRole("menuitem", { name: "Host ID 복사" })).toBeNull();
    fireEvent.click(
      await screen.findByRole("menuitem", { name: "Pane 정보…" }),
    );

    const dialog = await screen.findByRole("dialog", { name: "Pane 정보" });
    expect(dialog.textContent).toContain("agent:pane-info");
    expect(dialog.textContent).toContain("/repo/.worktrees/pane-info");
    expect(dialog.textContent).toContain("session-info");
    expect(dialog.textContent).toContain("workspace-info");
    expect(dialog.textContent).toContain("Space ID");
    expect(dialog.textContent).not.toContain("Desktop ID");
    expect(dialog.textContent).toContain("현재 · 정상");
    expect(dialog.textContent).toContain("epoch-info");
    expect(
      screen.getByRole("button", { name: "수신 seq 복사" }),
    ).toBeTruthy();
    expect(
      screen.getByRole("button", { name: "표시 seq 복사" }),
    ).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "수신 seq 복사" }));
    await waitFor(() =>
      expect(clipboardMocks.writeText).toHaveBeenLastCalledWith("42"),
    );
    fireEvent.click(screen.getByRole("button", { name: "표시 seq 복사" }));
    await waitFor(() =>
      expect(clipboardMocks.writeText).toHaveBeenLastCalledWith("42"),
    );

    fireEvent.click(screen.getByRole("button", { name: "Host 상태 복사" }));
    await waitFor(() =>
      expect(clipboardMocks.writeText).toHaveBeenCalledWith("현재 · 정상"),
    );
    expect(screen.getByRole("status").textContent).toBe("클립보드에 복사됨");

    clipboardMocks.writeText.mockRejectedValueOnce(new Error("clipboard denied"));
    fireEvent.click(screen.getByRole("button", { name: "Workspace ID 복사" }));
    await waitFor(() =>
      expect(screen.getByRole("status").textContent).toBe(
        "클립보드에 복사하지 못했습니다",
      ),
    );
    expect(clipboardMocks.writeText).toHaveBeenLastCalledWith("workspace-info");
  });

  it("splits an SSH Agent from the live Agent authority with empty params", () => {
    workspaceRuntimeMocks.desktopId = "space-remote";
    const binding = remoteHmuxManagedBinding(
      "remote-session",
      "remote-workspace",
      "host-current",
      "bridge-current",
    );
    const agent = remoteRehostAgent(binding);
    useStore.setState({
      agents: [agent],
      projects: [
        {
          id: agent.projectId,
          name: "Remote",
          path: "/srv/repo",
          kind: "ssh",
          isRepo: true,
          sshHostId: "host-current",
        },
      ],
      sessionCwd: { [agent.sessionId]: "/srv/repo/live" },
    });
    renderAgentPane(agent);

    fireEvent.click(screen.getByLabelText("오른쪽으로 분할"));

    expect(paneSplitMocks.openSplitLauncherPanel).toHaveBeenCalledWith(
      "space-remote",
      {
        kind: "ssh",
        hostId: "host-current",
        cwd: "/srv/repo/live",
      },
      { referencePanel: `agent:${agent.id}`, direction: "right" },
    );
    expect(paneSplitMocks.openTerminalPanel).not.toHaveBeenCalled();
  });

  it("closes a canonical Agent pane with empty params", async () => {
    const binding = hmuxManagedBinding("close-session", "close-workspace");
    const agent = localRehostAgent(binding);
    useStore.setState({
      agents: [agent],
      projects: [localProject(agent.projectId, "Project", "/repo")],
    });
    const props = paneProps(`agent:${agent.id}`, {});
    render(<PaneChrome {...props} />);

    fireEvent.click(screen.getByRole("button", { name: "닫기" }));

    await waitFor(() => expect(props.api.close).toHaveBeenCalledOnce());
  });

  it("renders one pane action model from the menu button and tab right-click", async () => {
    const { container } = renderPane("term:shared-menu", {
      sessionId: "shared-menu",
      cwd: "/repo",
    });

    openPaneMenu();
    const dropdown = await screen.findByRole("menu");
    const dropdownLabels = Array.from(
      dropdown.querySelectorAll<HTMLElement>("[role='menuitem']"),
      (item) => item.textContent,
    );
    // 정체 관련 순서: 이름 변경 → 정보 → 고정. 이 fixture는 desktop이 없어 분할 섹션이
    // 아예 만들어지지 않으므로 두 표면이 그대로 같다(→ PaneActionMenu.test).
    expect(dropdownLabels).toEqual([
      "Pane 제목 변경…",
      "Pane 정보…",
      "Pane 고정",
      "닫기",
    ]);

    fireEvent.keyDown(dropdown, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());

    const chrome = container.querySelector<HTMLElement>(".pane-chrome");
    expect(chrome).toBeTruthy();
    fireEvent.contextMenu(chrome as HTMLElement, { clientX: 40, clientY: 20 });
    const contextMenu = await screen.findByRole("menu");
    const contextLabels = Array.from(
      contextMenu.querySelectorAll<HTMLElement>("[role='menuitem']"),
      (item) => item.textContent,
    );
    expect(contextLabels).toEqual(dropdownLabels);
  });

  it("dismisses the pane dropdown after one outside pointer interaction", async () => {
    const outsideAction = vi.fn();
    render(
      <>
        <button type="button" onClick={outsideAction}>
          Outside action
        </button>
        <PaneChrome
          {...paneProps("term:outside-dismiss", {
            sessionId: "outside-dismiss",
            cwd: "/repo",
          })}
        />
      </>,
    );

    openPaneMenu();
    await screen.findByRole("menu");
    expect(document.body.style.pointerEvents).not.toBe("none");

    fireEvent.pointerDown(screen.getByRole("button", { name: "Outside action" }));
    fireEvent.click(screen.getByRole("button", { name: "Outside action" }));

    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    expect(outsideAction).toHaveBeenCalledOnce();
  });

  it("copies the host ID and pane ID only from Pane information", async () => {
    renderPane("ssh:copy-pane", {
      binding: legacySshBinding("session-copy-id", "ssh-host-id"),
      cwd: "/repo",
    });

    openPaneMenu();
    fireEvent.click(await screen.findByRole("menuitem", { name: "Pane 정보…" }));
    fireEvent.click(await screen.findByRole("button", { name: "Host ID 복사" }));
    await waitFor(() => expect(clipboardMocks.writeText).toHaveBeenCalledWith("ssh-host-id"));
    fireEvent.click(screen.getByRole("button", { name: "Pane ID 복사" }));
    await waitFor(() =>
      expect(clipboardMocks.writeText).toHaveBeenLastCalledWith("ssh:copy-pane"),
    );
  });

  it("marks only the exact pane published by Spaces hover", () => {
    setSpacesPaneHover(spacesPaneHoverKey("detached", "term:hovered"));
    const { container } = render(
      <>
        <section className="dv-groupview">
          <PaneChrome
            {...paneProps("term:hovered", {
              sessionId: "hovered",
              cwd: "/repo",
            })}
          />
        </section>
        <section className="dv-groupview">
          <PaneChrome
            {...paneProps("term:other", {
              sessionId: "other",
              cwd: "/repo",
            })}
          />
        </section>
      </>,
    );

    const groups = container.querySelectorAll(".dv-groupview");
    expect(groups[0]?.hasAttribute("data-spaces-pane-hovered")).toBe(true);
    expect(groups[1]?.hasAttribute("data-spaces-pane-hovered")).toBe(false);
  });

  it("renders a legacy terminal pane with its session title", () => {
    useStore.setState({
      sessionTitle: { "sess-1": "zsh" },
      sessionCwd: { "sess-1": "/repo" },
    });
    renderPane("term:sess-1", { sessionId: "sess-1", cwd: "/repo" });
    expect(screen.getByText("zsh")).toBeTruthy();
  });

  it("updates a native Agent pane from its live terminal title without remounting", () => {
    const binding = hmuxManagedBinding("session-title", "workspace-title");
    const agent = makeAgent({
      id: "terminal-title-agent",
      sessionId: "session-title",
      runtimeBinding: binding,
    });
    useStore.setState({ agents: [agent] });
    const { container } = renderAgentPane(agent, { binding });
    const pane = container.querySelector(".pane-chrome");

    act(() => {
      useStore.setState({
        sessionTitle: { "session-title": "Review authentication flow" },
      });
    });

    expect(screen.getByText("Review authentication flow")).toBeTruthy();
    expect(container.querySelector(".pane-chrome")).toBe(pane);
  });

  it("uses a structured conversation title as the pane's primary name", () => {
    const agent = makeAgent({
      id: "structured-title-agent",
      interactionProfile: {
        schemaVersion: 1,
        kind: "structured_protocol",
        backendProfileId: "local",
        interactionSessionId: "interaction-title",
      },
    });
    useStore.setState({ agents: [agent] });

    const { container } = renderAgentPane(agent);
    const pane = container.querySelector(".pane-chrome");
    expect(container.querySelector("[data-pane-title]")?.textContent).toBe(
      "structured-title-agent",
    );

    act(() => {
      publishConversationTitle(agent.id, "✻ Review authentication flow");
    });

    expect(container.querySelector("[data-pane-title]")?.textContent).toBe(
      "Review authentication flow",
    );
    expect(container.querySelector("[data-pane-conversation-title]")).toBeNull();
    expect(container.querySelector("[data-pane-agent-identity]")).toBeNull();
    expect(
      container.querySelector("[data-pane-title]")?.getAttribute("title"),
    ).toContain("Review authentication flow");

    act(() => {
      useStore.setState({ agents: [{ ...agent, displayName: "fix-uiux" }] });
    });
    expect(container.querySelector("[data-pane-title]")?.textContent).toBe(
      "fix-uiux",
    );
    expect(container.querySelector(".pane-chrome")).toBe(pane);
  });

  it("uses a native provider conversation title as the pane's primary name", () => {
    const binding = hmuxManagedBinding("session-native-title", "workspace-native-title");
    const agent = makeAgent({
      id: "native-conversation-title-agent",
      name: "codex-10",
      displayName: "codex-10",
      sessionId: "session-native-title",
      conversationId: "thread-native-title",
      runtimeBinding: binding,
    });
    useStore.setState({ agents: [agent] });
    const { container } = renderAgentPane(agent, { binding });

    act(() => {
      publishConversationTitle(agent.id, "clean code");
    });

    expect(container.querySelector("[data-pane-title]")?.textContent).toBe(
      "clean code",
    );
  });

  it("reveals a clipped pane title only after a deliberate hover", () => {
    vi.useFakeTimers();
    try {
      const title = "a deliberately long Agent display name";
      const agent = makeAgent({ id: "long-title-agent", displayName: title });
      useStore.setState({ agents: [agent] });
      const { container } = renderAgentPane(agent);
      const content = screen.getByText(title);
      const viewport = container.querySelector("[data-pane-title]");
      expect(viewport).toBeTruthy();
      Object.defineProperty(viewport, "clientWidth", {
        configurable: true,
        value: 100,
      });
      Object.defineProperty(content, "scrollWidth", {
        configurable: true,
        value: 240,
      });

      fireEvent.pointerEnter(viewport as Element, { pointerType: "mouse" });
      act(() => vi.advanceTimersByTime(OVERFLOW_REVEAL_DELAY_MS - 1));
      expect(content.style.transform).not.toContain("-140px");

      act(() => vi.advanceTimersByTime(1));
      expect(content.style.transform).toContain("-140px");
    } finally {
      vi.clearAllTimers();
      vi.useRealTimers();
    }
  });

  it("shows hmux session name and host build in the badge (다중 빌드 가시화 회귀)", async () => {
    const workspaceId = "ws-1";
    const sessionId = "standalone_abc";
    useStore.setState({
      // 배지는 하드 문제(error/stale)에서만 드러난다 — 진단 내용(빌드 버전 등)은
      // 그때 그대로 보여야 한다.
      hmuxSessionMetadata: {
        [hmuxSessionMetadataKey(workspaceId, sessionId)]: {
          sessionId,
          sessionName: "web-dev",
          workspaceId,
          sessionClass: "standalone",
          lifecycle: "ready",
          hostBuildVersion: "0.1.1+abcdef123456",
          terminalEpoch: "1",
          outputSeq: "0",
          capabilities: [],
        },
      },
    });
    seedTestPaneHealth("detached:term:standalone_abc", {
      state: "error",
      terminalEpoch: "1",
      updatedAt: 1,
    });
    renderPane("term:standalone_abc", {
      sessionId,
      binding: bareStandaloneBinding(sessionId, workspaceId),
    });
    // 본문은 상태 문구뿐 — 세션 이름·빌드 등 진단은 title에만 남는다
    // (Pinpoint 제보: pane에 세션 이름을 보여주지 말 것).
    const badge = screen.getByText("연결 오류");
    expect(screen.queryByText(/web-dev/)).toBeNull();
    const hint = await hoverHint(badge);
    expect(hint).toContain("web-dev");
    expect(hint).toContain("0.1.1+abcdef123456");
    expect(hint).toContain("세션 종류: 독립형");
    expect(hint).toMatch(/^이 pane은 세션에 연결되어 있지 않습니다\./);
  });

  it("keeps the hard-state badge nameless even without metadata", () => {
    const workspaceId = "ws-1";
    const sessionId = "standalone_noname";
    seedTestPaneHealth("detached:term:standalone_noname", {
      state: "error",
      terminalEpoch: "1",
      updatedAt: 1,
    });
    renderPane("term:standalone_noname", {
      sessionId,
      binding: bareStandaloneBinding(sessionId, workspaceId),
    });
    expect(screen.getByText("연결 오류")).toBeTruthy();
    expect(screen.queryByText("HMUX")).toBeNull();
  });

  it("keeps an exact live pane attachment authoritative over a stale catalog probe", () => {
    const workspaceId = "ws-live-pane";
    const sessionId = "managed-live-pane";
    useStore.setState({
      hmuxSessionMetadata: hmuxSessionMetadataFixture({
        sessionId,
        workspaceId,
        lifecycle: "unavailable",
        manifestLifecycle: "ready",
        health: "stale_transport",
        terminalEpoch: "epoch-live",
        outputSeq: "42",
      }),
    });
    seedTestPaneHealth(`detached:term:${sessionId}`, {
      state: "live",
      terminalEpoch: "epoch-live",
      receivedSequence: "42",
      presentedSequence: "42",
      updatedAt: 1,
    });

    renderPane(`term:${sessionId}`, {
      sessionId,
      binding: hmuxManagedBinding(sessionId, workspaceId),
    });

    expect(screen.queryByText("연결 오류")).toBeNull();
    expect(screen.queryByText("응답 지연")).toBeNull();
  });

  it("hides the identity badge while the session is healthy (Pinpoint 제보)", () => {
    // 세션 정보는 라벨과 hover title이 이미 말한다 — 평상시 배지는 소음이다.
    const workspaceId = "ws-1";
    const sessionId = "standalone_quiet";
    renderPane("term:standalone_quiet", {
      sessionId,
      binding: bareStandaloneBinding(sessionId, workspaceId),
    });
    expect(screen.queryByText("HMUX")).toBeNull();
  });

  it("keeps renderer catch-up out of connection-error chrome", () => {
    const workspaceId = "ws-render-backlog";
    const sessionId = "standalone_render_backlog";
    seedTestPaneHealth(`detached:term:${sessionId}`, {
      state: "recovering",
      reason: "render_backlog",
      receivedSequence: "486127",
      presentedSequence: "486063",
      updatedAt: 1,
    });
    renderPane(`term:${sessionId}`, {
      sessionId,
      binding: bareStandaloneBinding(sessionId, workspaceId),
    });

    expect(screen.queryByText("연결 오류")).toBeNull();
    expect(screen.queryByText("응답 지연")).toBeNull();
    expect(screen.queryByRole("button", { name: "화면 새로고침" })).toBeNull();
  });

  it("does not rerender pane chrome for sequence-only Hmux health progress", () => {
    const sessionId = "health-sequence";
    const paneHealthId = `detached:term:${sessionId}`;
    testPaneHealthIds.add(paneHealthId);
    const chromeCommits = vi.fn();
    const { result } = renderHook(() =>
      useStructuredTerminalPaneHealth(paneHealthId),
    );
    act(() => {
      result.current({
        kind: "frame_presented",
        terminalEpoch: "epoch-1",
        sequence: "41",
      });
    });
    render(
      <Profiler id="pane-chrome" onRender={chromeCommits}>
        <PaneChrome
          {...paneProps(`term:${sessionId}`, {
            sessionId,
            binding: bareStandaloneBinding(sessionId, "ws-health-sequence"),
          })}
        />
      </Profiler>,
    );
    const baselineCommits = chromeCommits.mock.calls.length;

    act(() => {
      result.current({
        kind: "frame_received",
        terminalEpoch: "epoch-1",
        sequence: "42",
      });
    });
    act(() => {
      result.current({
        kind: "frame_presented",
        terminalEpoch: "epoch-1",
        sequence: "42",
      });
    });

    expect(getHmuxPaneHealth(paneHealthId)).toMatchObject({
      state: "live",
      terminalEpoch: "epoch-1",
      receivedSequence: "42",
      presentedSequence: "42",
    });
    expect(chromeCommits).toHaveBeenCalledTimes(baselineCommits);

    act(() => {
      result.current({
        kind: "connection",
        state: "error",
        reason: "transport_closed",
      });
    });
    expect(chromeCommits.mock.calls.length).toBeGreaterThan(baselineCommits);
    expect(screen.getByText("연결 오류")).toBeTruthy();
  });

  it("does not rerender a closed pane menu for another Agent conversation update", async () => {
    const currentAgent = makeAgent({
      id: "current-agent",
      projectId: "project-1",
    });
    const otherAgent = makeAgent({
      id: "other-agent",
      displayName: "Candidate before",
      projectId: "project-1",
      conversationId: "conversation-before",
    });
    workspaceRuntimeMocks.desktopId = "desktop-1";
    useStore.setState({
      agents: [currentAgent, otherAgent],
      projects: [localProject("project-1", "Project", "/repo")],
    });
    const chromeCommits = vi.fn();
    render(
      <Profiler id="pane-chrome" onRender={chromeCommits}>
        <PaneChrome {...paneProps(`agent:${currentAgent.id}`, { agentRef: { agentId: currentAgent.id } })} />
      </Profiler>,
    );
    const closedBaselineCommits = chromeCommits.mock.calls.length;

    act(() => {
      useStore.setState((state) => ({
        agents: state.agents.map((candidate) =>
          candidate.id === otherAgent.id
            ? { ...candidate, conversationId: "conversation-after" }
            : candidate,
        ),
      }));
    });

    expect(chromeCommits).toHaveBeenCalledTimes(closedBaselineCommits);
    act(() => {
      useStore.setState((state) => ({
        agents: state.agents.map((candidate) =>
          candidate.id === otherAgent.id
            ? { ...candidate, displayName: "Candidate current" }
            : candidate,
        ),
      }));
    });
    expect(chromeCommits).toHaveBeenCalledTimes(closedBaselineCommits);

    openPaneMenu();
    const switchAgent = await screen.findByRole("menuitem", {
      name: "에이전트로 교체",
    });
    switchAgent.focus();
    fireEvent.keyDown(switchAgent, { key: "ArrowRight" });
    expect(
      await screen.findByRole("menuitem", { name: /Candidate current/ }),
    ).toBeTruthy();
    const openBaselineCommits = chromeCommits.mock.calls.length;
    act(() => {
      useStore.setState((state) => ({
        agents: state.agents.map((candidate) =>
          candidate.id === otherAgent.id
            ? { ...candidate, displayName: "Candidate after" }
            : candidate,
        ),
      }));
    });
    expect(chromeCommits.mock.calls.length).toBeGreaterThan(openBaselineCommits);
    expect(
      await screen.findByRole("menuitem", { name: /Candidate after/ }),
    ).toBeTruthy();
  });

  it("keeps Agent switch candidates live in the tab context menu", async () => {
    const currentAgent = makeAgent({
      id: "context-current-agent",
      projectId: "project-1",
    });
    const otherAgent = makeAgent({
      id: "context-other-agent",
      displayName: "Context candidate",
      projectId: "project-1",
    });
    workspaceRuntimeMocks.desktopId = "desktop-1";
    useStore.setState({
      agents: [currentAgent, otherAgent],
      projects: [localProject("project-1", "Project", "/repo")],
    });
    const { container } = renderAgentPane(currentAgent);

    const chrome = container.querySelector<HTMLElement>(".pane-chrome");
    expect(chrome).toBeTruthy();
    fireEvent.contextMenu(chrome as HTMLElement, {
      clientX: 40,
      clientY: 20,
    });
    const switchAgent = await screen.findByRole("menuitem", {
      name: "에이전트로 교체",
    });
    switchAgent.focus();
    fireEvent.keyDown(switchAgent, { key: "ArrowRight" });

    expect(
      await screen.findByRole("menuitem", { name: /Context candidate/ }),
    ).toBeTruthy();
    act(() => {
      useStore.setState((state) => ({
        agents: state.agents.map((candidate) =>
          candidate.id === otherAgent.id
            ? { ...candidate, displayName: "Context candidate after" }
            : candidate,
        ),
      }));
    });
    expect(
      await screen.findByRole("menuitem", { name: /Context candidate after/ }),
    ).toBeTruthy();
  });

  it("shows a menu-only managed promotion action for an idle standalone Codex pane", async () => {
    const workspaceId = "ws-1";
    const sessionId = "standalone-codex";
    useStore.setState({
      projects: [localProject("project-1", "repo", "/repo")],
      sessionAgent: { [sessionId]: "codex" },
      sessionAgentRuntimeState: { [sessionId]: terminalRuntime("waiting") },
      sessionCwd: { [sessionId]: "/repo/.worktrees/agent-a" },
    });
    renderPane(`term:${sessionId}`, {
      sessionId,
      cwd: "/repo/.worktrees/agent-a",
      binding: hmuxStandaloneBinding(sessionId, workspaceId),
    });

    expect(screen.queryByLabelText("관리 세션으로 전환")).toBeNull();
    openPaneMenu();
    expect((await screen.findByRole("menuitem", { name: "관리 세션으로 전환" })).hasAttribute("data-disabled")).toBe(false);
  });

  it("offers the managed promotion on a terminal backed by the canonical managed shell", async () => {
    const sessionId = "managed-shell-codex";
    useStore.setState({
      projects: [localProject("project-1", "repo", "/repo")],
      sessionAgent: { [sessionId]: "codex" },
      sessionAgentRuntimeState: { [sessionId]: terminalRuntime("waiting") },
      sessionCwd: { [sessionId]: "/repo" },
    });
    renderPane(`term:${sessionId}`, {
      sessionId,
      cwd: "/repo",
      binding: hmuxManagedBinding(sessionId, "dure-local-shells-v1"),
    });

    openPaneMenu();
    expect((await screen.findByRole("menuitem", { name: "관리 세션으로 전환" })).hasAttribute("data-disabled")).toBe(false);
  });

  it("says that a terminal ended, and nothing while it runs", () => {
    const sessionId = "managed-shell-ended";
    const workspaceId = "dure-local-shells-v1";
    renderPane(`term:${sessionId}`, {
      sessionId,
      cwd: "/repo",
      binding: hmuxManagedBinding(sessionId, workspaceId),
    });
    expect(screen.queryByText(t("common.exited"))).toBeNull();
    const paneHealthId = `detached:term:${sessionId}`;
    testPaneHealthIds.add(paneHealthId);
    act(() => publishHmuxPaneHealthObservation(paneHealthId, { kind: "connection", state: "ended" }));
    expect(screen.getByText(t("common.exited"))).toBeTruthy();
  });

  it("never offers local promotion on a remote standalone shell", async () => {
    const sessionId = "remote-codex";
    useStore.setState({
      projects: [localProject("project-1", "repo", "/repo")],
      sessionAgent: { [sessionId]: "codex" },
      sessionAgentRuntimeState: { [sessionId]: terminalRuntime("waiting") },
      sessionCwd: { [sessionId]: "/repo" },
    });
    renderPane(`term:${sessionId}`, {
      sessionId,
      cwd: "/repo",
      binding: remoteHmuxStandaloneBinding(sessionId, "ws-remote", "host-1", "nonce-1"),
    });

    openPaneMenu();
    await screen.findByRole("menu");
    expect(screen.queryByRole("menuitem", { name: "관리 세션으로 전환" })).toBeNull();
  });

  it("explains why a working standalone Codex pane cannot be promoted yet", async () => {
    const workspaceId = "ws-1";
    const sessionId = "standalone-working";
    useStore.setState({
      projects: [localProject("project-1", "repo", "/repo")],
      sessionAgent: { [sessionId]: "codex" },
      sessionAgentRuntimeState: { [sessionId]: terminalRuntime("working") },
      sessionCwd: { [sessionId]: "/repo" },
    });
    renderPane(`term:${sessionId}`, {
      sessionId,
      cwd: "/repo",
      binding: hmuxStandaloneBinding(sessionId, workspaceId),
    });

    openPaneMenu();
    const item = await screen.findByRole("menuitem", { name: /관리 세션으로 전환/ });
    expect(item.getAttribute("aria-disabled")).toBe("true");
    expect(item.textContent).toContain("에이전트가 작업을 마치면 관리 세션으로 전환할 수 있습니다.");
  });

  function managedMetadata(
    workspaceId: string,
    sessionId: string,
    health: "current_healthy" | "compatible_old_healthy" | "stale_transport",
  ): Record<string, HmuxSessionSummary> {
    return hmuxSessionMetadataFixture({
      sessionId,
      sessionName: "codex-1",
      workspaceId,
      health,
      terminalEpoch: "1",
    });
  }

  function currentAgent(activity: "waiting" | "working") {
    const agent = localRehostAgent(hmuxManagedBinding("restart", "ws-local"));
    useBackendCompatibilityStore.setState({
      localBackend: { profileId: "local", remote: null, kind: "current", version: "0.2.151" },
    });
    useStore.setState({
      agents: [agent], projects: [localProject(agent.projectId, "Project", "/repo")],
      agentActivity: { [agent.id]: activity },
      sessionAgentRuntimeState: { [agent.sessionId]: terminalRuntime(activity) },
    });
    return agent;
  }

  it.each(["dropdown", "context"])("groups the two restart choices once in the %s", async (surface) => {
    const agent = currentAgent("working");
    const { container } = renderAgentPane(agent);
    if (surface === "context") fireEvent.contextMenu(container.querySelector(".pane-chrome")!);
    else openPaneMenu();
    const menu = await screen.findByRole("menu");
    const items = within(menu).getAllByRole("menuitem");
    const entries = items.filter(item => /다시 시작|새로고침/.test(item.textContent!));
    expect(items[0].textContent).toContain(t("workspace.quickCommands.menu"));
    expect(items.slice(1, 3)).toEqual(entries);
    expect(entries.map(item => item.textContent?.trim())).toEqual([
      "이번 턴이 끝나면 다시 시작", "지금 다시 시작현재 턴을 중단합니다.",
    ]);
    expect(entries[0].nextElementSibling).toBe(entries[1]);
    fireEvent.click(entries[0]);
    await waitFor(() => expect(updateMocks.update).toHaveBeenCalledWith(expect.objectContaining({ restart: true })));
    expect(refreshMocks.resumeExactManagedAgentPane).not.toHaveBeenCalled();
  });

  it("lets a row restart now only through its own mounted pane", async () => {
    const agent = currentAgent("working");
    render(
      <AgentContextMenu agent={agent} presentFork={vi.fn()}>
        <button type="button">Work row</button>
      </AgentContextMenu>,
    );
    fireEvent.contextMenu(screen.getByText("Work row"));
    const after = await screen.findByRole("menuitem", { name: "이번 턴이 끝나면 다시 시작" });
    const now = () => screen.queryByRole("menuitem", { name: /^지금 다시 시작/ });
    expect(now()).toBeNull();
    const pane = renderAgentPane(agent);
    await waitFor(() => expect(now()).toBeTruthy());
    expect(after.nextElementSibling).toBe(now());
    pane.unmount();
    expect(now()).toBeNull();
    renderAgentPane(agent);
    fireEvent.click(await screen.findByRole("menuitem", { name: /^지금 다시 시작/ }));
    await waitFor(() => expect(refreshMocks.resumeExactManagedAgentPane).toHaveBeenCalledWith(
      agent.id, `agent:${agent.id}`, "conversation-1", undefined,
    ));
    expect(updateMocks.update).not.toHaveBeenCalled();
  });

  it("rechecks the turn before a deferred Restart even without a reachable run", async () => {
    const agent = currentAgent("waiting");
    useBackendCompatibilityStore.setState({ localBackend: null });
    renderAgentPane(agent);
    openPaneMenu();
    const restart = await screen.findByRole("menuitem", { name: "다시 시작" });
    fireEvent.click(restart);
    act(() => useStore.setState({ sessionAgentRuntimeState: { [agent.sessionId]: terminalRuntime("working") } }));
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    expect(refreshMocks.resumeExactManagedAgentPane).not.toHaveBeenCalled();
  });

  it.each(["agent_working", "controller_input_pending"] as const)(
    "lets the backend protect %s that appeared after Restart was drawn", async (reason) => {
      const agent = currentAgent("waiting");
      updateMocks.host.resting = { kind: "ready", scheduled: false };
      updateMocks.update.mockResolvedValueOnce({ kind: "waiting", reason, message: "" });
      renderAgentPane(agent);
      openPaneMenu();
      const menu = await screen.findByRole("menu");
      const restart = within(menu).getByRole("menuitem", { name: "다시 시작" });
      expect(within(menu).queryByRole("menuitem", { name: /새로고침/ })).toBeNull();
      act(() => {
        if (reason === "agent_working") {
          useStore.setState({ sessionAgentRuntimeState: { [agent.sessionId]: terminalRuntime("working") } });
        }
        fireEvent.click(restart);
      });
      await waitFor(() => expect(getAgentUpdateRun().rows[0]?.state).toMatchObject({ reason }));
      expect(refreshMocks.resumeExactManagedAgentPane).not.toHaveBeenCalled();
      openPaneMenu();
      const cancel = await screen.findByRole("menuitem", { name: "다시 시작 취소" });
      expect(cancel.nextElementSibling?.textContent).toBe("지금 다시 시작" +
        (reason === "agent_working" ? "현재 턴을 중단합니다." : "보내지 않은 글은 사라집니다."));
      fireEvent.click(cancel);
      await waitFor(() => expect(getAgentUpdateRun().rows).toHaveLength(0));
    },
  );

  it("offers no rehost for a local Agent on the installed build: Refresh is enough", async () => {
    const binding = hmuxManagedBinding("local-current", "ws-local");
    const localAgent = localRehostAgent(binding, { projectId: "project-local" });
    useStore.setState({
      agents: [localAgent],
      hmuxSessionMetadata: managedMetadata(
        binding.workspaceId,
        binding.sessionId,
        "current_healthy",
      ),
    });
    renderAgentPane(localAgent, { binding, sessionId: binding.sessionId });
    openPaneMenu();

    expect(await screen.findByRole("menuitem", { name: /^지금 다시 시작/ })).toBeTruthy();
    expect(screen.queryByRole("menuitem", { name: "현재 빌드로 다시 시작" })).toBeNull();
    expect(screen.queryByRole("menuitem", { name: /Dure .*업데이트/ })).toBeNull();
  });

  it.each(["context", "dropdown"] as const)(
    "refreshes the exact conversation on a new Host from the pane %s menu",
    async (surface) => {
      const agent = localRehostAgent(hmuxManagedBinding("refresh-old", "ws-refresh"));
      useStore.setState({ agents: [agent] });
      const { container } = renderAgentPane(agent);
      if (surface === "context") {
        fireEvent.contextMenu(container.querySelector(".pane-chrome") as HTMLElement);
      } else {
        openPaneMenu();
      }
      fireEvent.click(await screen.findByRole("menuitem", { name: /^지금 다시 시작/ }));

      await waitFor(() => expect(refreshMocks.resumeExactManagedAgentPane).toHaveBeenCalledWith(
        agent.id, `agent:${agent.id}`, "conversation-1", undefined,
      ));
      expect(buildRehostMocks.rehostManagedBuild).not.toHaveBeenCalled();
    },
  );

  it("keeps Refresh disabled until the current conversation identity arrives", async () => {
    const agent = localRehostAgent(hmuxManagedBinding("refresh-no-id", "ws-refresh"), {
      conversationId: undefined,
    });
    useStore.setState({ agents: [agent] });
    renderAgentPane(agent);
    openPaneMenu();
    const refresh = await screen.findByRole("menuitem", { name: /^지금 다시 시작/ });
    expect(refresh.getAttribute("aria-disabled")).toBe("true");
    expect(refresh.textContent).toContain(t("workspace.refresh.identityUnavailable"));
    fireEvent.click(refresh);
    expect(refreshMocks.resumeExactManagedAgentPane).not.toHaveBeenCalled();
    act(() => useStore.setState({ agents: [{ ...agent, conversationId: "observed-conversation" }] }));
    fireEvent.click(screen.getByRole("menuitem", { name: /^지금 다시 시작/ }));
    await waitFor(() => expect(refreshMocks.resumeExactManagedAgentPane).toHaveBeenCalledWith(
      agent.id, `agent:${agent.id}`, "observed-conversation", undefined,
    ));
  });

  it("refreshes the Host-projected conversation instead of a stale legacy ID", async () => {
    const binding = hmuxManagedBinding("refresh-projected", "ws-refresh");
    const fence = stopFenceFixture();
    const agent = localRehostAgent({
      ...binding,
      stopFence: fence,
      conversationIdentity: {
        schemaVersion: 1, ...fence,
        sessionId: binding.sessionId, workspaceId: binding.workspaceId,
        providerId: "codex", conversationId: "host-conversation",
        revision: "2", observedThroughOutputSeq: "8", source: "provider_event",
      },
    }, { conversationId: "stale-legacy-conversation" });
    useStore.setState({ agents: [agent] });
    renderAgentPane(agent);
    openPaneMenu();
    fireEvent.click(await screen.findByRole("menuitem", { name: /^지금 다시 시작/ }));
    await waitFor(() => expect(refreshMocks.resumeExactManagedAgentPane).toHaveBeenCalledWith(
      agent.id, `agent:${agent.id}`, "host-conversation", undefined,
    ));
  });

  it.each(["resolve", "reject"] as const)(
    "retains the pane and excludes competing Host actions until Refresh %s settles",
    async (outcome) => {
      const agent = olderLocalAgent(hmuxManagedBinding("refresh-pending", "ws-refresh"));
      let settle!: () => void;
      refreshMocks.resumeExactManagedAgentPane.mockImplementationOnce(
        () => new Promise<void>((resolve, reject) => {
          settle = outcome === "resolve" ? resolve : () => reject(new Error("refresh failed"));
        }),
      );
      const { container } = renderAgentPane(agent);
      const retainedPane = screen.getByTestId("retained-pane");
      openPaneMenu();
      fireEvent.click(await screen.findByRole("menuitem", { name: /^지금 다시 시작/ }));
      await waitFor(() => expect(refreshMocks.resumeExactManagedAgentPane).toHaveBeenCalledOnce());
      expect(retainedPane.parentElement?.hasAttribute("inert")).toBe(true);
      expect(screen.getByRole("status").textContent).toContain("다시 시작하는 중…");
      fireEvent.contextMenu(container.querySelector(".pane-chrome") as HTMLElement);
      for (const name of [/^지금 다시 시작/, UPDATE_ITEM]) {
        const item = await screen.findByRole("menuitem", { name });
        expect(item.getAttribute("aria-disabled")).toBe("true");
        fireEvent.click(item);
      }
      expect(refreshMocks.resumeExactManagedAgentPane).toHaveBeenCalledOnce();
      expect(buildRehostMocks.rehostManagedBuild).not.toHaveBeenCalled();
      expect(updateMocks.update).not.toHaveBeenCalled();
      await act(async () => settle());
      expect(screen.getByTestId("retained-pane")).toBe(retainedPane);
      expect(retainedPane.parentElement?.hasAttribute("inert")).toBe(false);
      expect(screen.getByRole("menuitem", { name: /^지금 다시 시작/ }).getAttribute("aria-disabled")).not.toBe("true");
    },
  );

  it("does not offer local exact Refresh on an SSH Agent pane", async () => {
    const agent = remoteRehostAgent(remoteHmuxManagedBinding("remote", "ws-remote", "host-1", "bridge-1"));
    useStore.setState({ agents: [agent] });
    renderAgentPane(agent);
    openPaneMenu();
    await screen.findByRole("menuitem", { name: /^지금 다시 시작\s*현재 턴을 중단합니다\.$/ });
    expect(screen.queryByRole("menuitem", { name: /^새로고침/ })).toBeNull();
  });

  function olderRemoteAgent(sessionId: string) {
    const binding = remoteHmuxManagedBinding(
      sessionId, "ws-remote", "host-1", "bridge-1",
      undefined, undefined, undefined, undefined, "build",
    );
    const agent = remoteRehostAgent(binding);
    useBackendCompatibilityStore.setState({
      backends: [{ profileId: "build", remote: null, kind: "current", version: "0.2.151" }],
      profiles: [testDureBackendProfile("build", "ssh")],
    });
    useStore.setState({
      agents: [agent],
      projects: [{
        id: "project-remote", name: "Remote", path: "/srv/repo",
        kind: "ssh", sshHostId: "host-1", isRepo: true,
      }],
    });
    seedAgentHostBuild(agent, "0.2.142", "build");
    return agent;
  }

  it("restarts a working SSH agent directly beside its guarded update", async () => {
    const agent = olderRemoteAgent("remote-now");
    useStore.setState({ agentActivity: { [agent.id]: "working" } });
    renderAgentPane(agent);
    const update = await findUpdateMenuItem();
    const now = screen.getByRole("menuitem", { name: /^지금 다시 시작\s*현재 턴을 중단합니다\. Dure 0\.2\.151 버전으로 시작합니다\.$/ });
    expect(update.nextElementSibling).toBe(now);
    fireEvent.click(now);
    await waitFor(() => expect(buildRehostMocks.rehostManagedBuild).toHaveBeenCalledOnce());
    expect(updateMocks.update).not.toHaveBeenCalled();
  });

  it("offers Update to on a server's agent whose Host runs an older Dure than its server's, and hands it to Update agents", async () => {
    const agent = olderRemoteAgent("remote-update");
    updateMocks.update.mockResolvedValueOnce({ kind: "updated" });
    renderAgentPane(agent);

    fireEvent.click(await findUpdateMenuItem());
    await waitFor(() =>
      expect(updateMocks.update).toHaveBeenCalledWith(
        expect.objectContaining({
          agentId: agent.id,
          profileId: "build",
          hostId: "host-1",
          fromVersion: "0.2.142",
          toVersion: "0.2.151",
        }),
      ),
    );
    expect(buildRehostMocks.rehostManagedBuild).not.toHaveBeenCalled();
  });

  it("gives a server's agent the run refused its build rehost back, since it has no Refresh", async () => {
    const agent = olderRemoteAgent("remote-refused");
    updateMocks.update.mockResolvedValueOnce({ kind: "refused", message: "no" });
    renderAgentPane(agent);

    fireEvent.click(await findUpdateMenuItem());
    await waitFor(() =>
      expect(getAgentUpdateRun().rows).toEqual([
        expect.objectContaining({ state: expect.objectContaining({ kind: "refused" }) }),
      ]),
    );
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    fireEvent.click(await findRehostMenuItem());
    await waitFor(() => expect(buildRehostMocks.rehostManagedBuild).toHaveBeenCalledOnce());
    expect(updateMocks.update).toHaveBeenCalledOnce();
  });

  it.each(["local", "ssh"] as const)(
    "shows Host replacement progress across the %s pane's temporary disconnect",
    async (source) => {
      const localBinding = hmuxManagedBinding("rehost-progress", "ws-progress");
      const agent = source === "local"
        ? olderLocalAgent(localBinding)
        : remoteRehostAgent(remoteHmuxManagedBinding(
            localBinding.sessionId, localBinding.workspaceId, "host-1", "bridge-1",
          ));
      const paneId = `agent:${agent.id}`;
      const healthId = `detached:${paneId}`;
      let finishRehost!: () => void;
      // A local agent's own Host replacement is Refresh; an SSH agent's is
      // its build rehost.
      (source === "local"
        ? refreshMocks.resumeExactManagedAgentPane
        : buildRehostMocks.rehostManagedBuild
      ).mockImplementationOnce(
        () => new Promise<void>((resolve) => { finishRehost = resolve; }),
      );
      useStore.setState({ agents: [agent] });
      const { container } = renderAgentPane(agent);
      const header = container.querySelector(".pane-chrome");

      if (source === "local") {
        openPaneMenu();
        fireEvent.click(await screen.findByRole("menuitem", { name: /^지금 다시 시작/ }));
        await waitFor(() =>
          expect(refreshMocks.resumeExactManagedAgentPane).toHaveBeenCalledOnce(),
        );
      } else {
        fireEvent.click(await findRehostMenuItem());
      }
      expect(header?.textContent).not.toContain("다시 시작하는 중…");
      expect(screen.getByRole("status").textContent).toContain("다시 시작하는 중…");
      act(() => {
        seedTestPaneHealth(healthId, {
          state: "error", reason: "transport_closed", updatedAt: 1,
        });
      });
      expect(screen.queryByText("연결 오류")).toBeNull();
      expect(screen.getByRole("status").textContent).toContain("다시 시작하는 중…");
      expect(getHmuxPaneHealth(healthId)?.state).toBe("error");

      await act(async () => {
        seedTestPaneHealth(healthId, {
          state: "live", terminalEpoch: "successor", presentedSequence: "1", updatedAt: 2,
        });
        finishRehost();
      });
      expect(screen.queryByText("다시 시작하는 중…")).toBeNull();
      expect(screen.queryByText("연결 오류")).toBeNull();
      expect(container.querySelector(".pane-chrome")).toBe(header);
    },
  );

  it("stops Host replacement progress and restores the observed error when it fails", async () => {
    const agent = olderLocalAgent(hmuxManagedBinding("rehost-failure", "ws-progress"));
    let failRehost!: (error: Error) => void;
    refreshMocks.resumeExactManagedAgentPane.mockImplementationOnce(
      () => new Promise<void>((_resolve, reject) => { failRehost = reject; }),
    );
    useStore.setState({ agents: [agent] });
    renderAgentPane(agent);
    openPaneMenu();
    fireEvent.click(await screen.findByRole("menuitem", { name: /^지금 다시 시작/ }));
    await waitFor(() =>
      expect(refreshMocks.resumeExactManagedAgentPane).toHaveBeenCalledOnce(),
    );
    expect(screen.getByRole("status").textContent).toContain("다시 시작하는 중…");
    await act(async () => {
      seedTestPaneHealth(`detached:agent:${agent.id}`, {
        state: "error", reason: "transport_closed", updatedAt: 1,
      });
      failRehost(new Error("rehost failed"));
    });
    expect(screen.queryByText("다시 시작하는 중…")).toBeNull();
    expect(screen.getByText("연결 오류")).toBeTruthy();
  });

  it("does not offer recovery for the source disconnect while its Host is being replaced", async () => {
    const binding = hmuxManagedBinding("rehost-recovery", "ws-progress");
    const agent = olderLocalAgent(binding);
    let finishRehost!: () => void;
    refreshMocks.resumeExactManagedAgentPane.mockImplementationOnce(
      () => new Promise<void>((resolve) => { finishRehost = resolve; }),
    );
    useStore.setState({ agents: [agent] });
    render(
      <>
        <PaneChrome {...paneProps(`agent:${agent.id}`, { agentRef: { agentId: agent.id } })} />
        <ManagedAgentRecoveryBar agentId={agent.id} panelId={`agent:${agent.id}`}
          binding={binding} onAvailabilityChange={() => {}} />
      </>,
    );
    openPaneMenu();
    fireEvent.click(await screen.findByRole("menuitem", { name: /^지금 다시 시작/ }));
    await waitFor(() =>
      expect(refreshMocks.resumeExactManagedAgentPane).toHaveBeenCalledOnce(),
    );
    act(() => {
      useStore.setState({
        hmuxSessionMetadata: managedMetadata(binding.workspaceId, binding.sessionId, "stale_transport"),
      });
    });
    try {
      // The bar yields to the pending rehost: neither exact resume nor the
      // reconnecting notice shows while the Host is being replaced.
      expect(screen.queryByRole("button", { name: /정확한 대화 재개/ })).toBeNull();
      expect(screen.queryByRole("button", { name: "다시 시작" })).toBeNull();
    } finally {
      await act(async () => { finishRehost(); });
    }
    // A failed census with no claim about the Host process is a reconnecting
    // state once the rehost settles: Refresh, never exact resume (#326).
    expect(screen.getByRole("button", { name: "다시 시작" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /정확한 대화 재개/ })).toBeNull();
  });

  it("advertises the visible update as a named pane action that answers pending, with the row's state", async () => {
    const binding = hmuxManagedBinding("local-named-action", "ws-local");
    const localAgent = olderLocalAgent(binding);
    const paneId = `agent:${localAgent.id}`;
    const unregisterStatus = registerPaneActions({ owner: {},
      paneId,
      status: "attached",
      actions: {},
    });
    updateMocks.update.mockResolvedValueOnce({
      kind: "waiting", reason: "agent_working", message: "",
    });
    try {
      renderAgentPane(localAgent, { binding, sessionId: binding.sessionId });

      await waitFor(() =>
        expect(paneActionSnapshot(paneId)?.actions).toContain("rehost"),
      );
      // A local agent's rehost hands it to Update agents: it still runs
      // the old release when the action answers, so the answer is pending.
      await expect(invokePaneAction(paneId, "rehost")).resolves.toEqual({
        ok: true,
        paneId,
        action: "rehost",
        result: {
          outcome: "pending",
          value: { state: "waiting", reason: "agent_working" },
        },
      });
      await waitFor(() =>
        expect(updateMocks.update).toHaveBeenCalledWith(
          expect.objectContaining({
            agentId: localAgent.id,
            fromVersion: "0.2.142",
            toVersion: "0.2.151",
          }),
        ),
      );
      expect(buildRehostMocks.rehostManagedBuild).not.toHaveBeenCalled();
      // The backend refused for now. While the run has it, the action stays
      // and answers with that row, and the run is not asked twice.
      await waitFor(() =>
        expect(getAgentUpdateRun().rows).toEqual([
          expect.objectContaining({ state: expect.objectContaining({ kind: "waiting" }) }),
        ]),
      );
      await waitFor(() =>
        expect(paneActionSnapshot(paneId)?.actions).toContain("rehost"),
      );
      await expect(invokePaneAction(paneId, "rehost")).resolves.toMatchObject({
        ok: true,
        result: {
          outcome: "pending",
          value: { state: "waiting", reason: "agent_working" },
        },
      });
      expect(updateMocks.update).toHaveBeenCalledOnce();
    } finally {
      unregisterStatus();
    }
  });

  it("advertises and invokes explicit permission-mode targets as named pane actions", async () => {
    const binding = hmuxManagedBinding("local-permissions", "ws-local");
    const localAgent = localRehostAgent(binding, { projectId: "project-local" });
    const paneId = `agent:${localAgent.id}`;
    const inspection = {
      agentId: localAgent.id,
      agentName: localAgent.name,
      providerId: localAgent.provider,
      permissionMode: "default",
      conversationId: localAgent.conversationId,
      sourceBinding: binding,
    };
    const unregisterStatus = registerPaneActions({ owner: {},
      paneId,
      status: "idle",
      actions: {},
    });
    let completeExecution!: () => void;
    permissionModeMocks.inspect.mockResolvedValueOnce(inspection);
    permissionModeMocks.execute.mockImplementationOnce(async () => {
      await new Promise<void>((resolve) => {
        completeExecution = resolve;
      });
      return {
        receipt: { targetMode: "skip_permissions" },
        presentation: "pending" as const,
      };
    });
    useStore.setState({
      agents: [localAgent],
      hmuxSessionMetadata: managedMetadata(
        binding.workspaceId,
        binding.sessionId,
        "current_healthy",
      ),
    });
    try {
      renderAgentPane(localAgent, { binding, sessionId: binding.sessionId });

      await waitFor(() =>
        expect(paneActionSnapshot(paneId)?.actions).toEqual(
          expect.arrayContaining([
            "permission_mode:default",
            "permission_mode:skip_permissions",
          ]),
        ),
      );
      const firstInvocation = invokePaneAction(
        paneId,
        "permission_mode:skip_permissions",
      );
      await waitFor(() => expect(permissionModeMocks.execute).toHaveBeenCalled());
      await expect(
        invokePaneAction(paneId, "permission_mode:skip_permissions"),
      ).resolves.toMatchObject({
        ok: false,
        error: { code: "pane_action_failed", retryable: true },
      });
      completeExecution();
      await expect(firstInvocation).resolves.toEqual({
        ok: true,
        paneId,
        action: "permission_mode:skip_permissions",
      });
      expect(permissionModeMocks.inspect).toHaveBeenCalledWith(
        localAgent.id,
        paneId,
      );
      expect(permissionModeMocks.execute).toHaveBeenCalledWith(
        inspection,
        "skip_permissions",
      );
      expect(permissionModeMocks.execute).toHaveBeenCalledTimes(1);
    } finally {
      unregisterStatus();
    }
  });

  it("does not advertise an unsupported skip-permissions target", async () => {
    const binding = hmuxManagedBinding("local-safe-only", "ws-local");
    const localAgent = localRehostAgent(binding, {
      projectId: "project-local",
      provider: "amp",
    });
    const paneId = `agent:${localAgent.id}`;
    const unregisterStatus = registerPaneActions({ owner: {},
      paneId,
      status: "idle",
      actions: {},
    });
    useStore.setState({ agents: [localAgent] });
    try {
      renderAgentPane(localAgent, { binding, sessionId: binding.sessionId });

      await waitFor(() =>
        expect(paneActionSnapshot(paneId)?.actions).toContain(
          "permission_mode:default",
        ),
      );
      expect(paneActionSnapshot(paneId)?.actions).not.toContain(
        "permission_mode:skip_permissions",
      );
    } finally {
      unregisterStatus();
    }
  });

  it("keeps permission-mode actions off remote managed Agent panes", async () => {
    const binding = remoteHmuxManagedBinding(
      "remote-permissions",
      "ws-remote",
      "host-remote",
      "bridge-remote",
    );
    const remoteAgent = remoteRehostAgent(binding);
    const paneId = `agent:${remoteAgent.id}`;
    const unregisterStatus = registerPaneActions({ owner: {},
      paneId,
      status: "idle",
      actions: {},
    });
    useStore.setState({ agents: [remoteAgent] });
    try {
      renderAgentPane(remoteAgent, { binding, sessionId: binding.sessionId });

      await waitFor(() =>
        expect(paneActionSnapshot(paneId)?.actions).toContain("rehost"),
      );
      expect(
        paneActionSnapshot(paneId)?.actions.some((action) =>
          action.startsWith("permission_mode:"),
        ),
      ).toBe(false);
    } finally {
      unregisterStatus();
    }
  });

  it("reports a named Rehost failure instead of swallowing it as UI feedback", async () => {
    const binding = remoteHmuxManagedBinding("remote-named-failure", "ws-remote", "host-1", "bridge-1");
    const agent = remoteRehostAgent(binding);
    const paneId = `agent:${agent.id}`;
    const unregisterStatus = registerPaneActions({ owner: {},
      paneId,
      status: "attached",
      actions: {},
    });
    buildRehostMocks.rehostManagedBuild.mockRejectedValueOnce(
      new Error("rehost failed"),
    );
    useStore.setState({ agents: [agent] });
    try {
      renderAgentPane(agent, { binding, sessionId: binding.sessionId });
      await waitFor(() =>
        expect(paneActionSnapshot(paneId)?.actions).toContain("rehost"),
      );

      await expect(invokePaneAction(paneId, "rehost")).resolves.toMatchObject({
        ok: false,
        error: { code: "pane_action_failed", message: "rehost failed" },
      });
      expect(toastMocks.error).not.toHaveBeenCalled();
    } finally {
      unregisterStatus();
    }
  });

  it("does not advertise Rehost when the pane has no rehost workflow", () => {
    const paneId = "term:plain";
    const unregisterStatus = registerPaneActions({ owner: {},
      paneId,
      status: "attached",
      actions: {},
    });
    try {
      renderPane(paneId, { sessionId: "plain", cwd: "/repo" });
      expect(paneActionSnapshot(paneId)?.actions).not.toContain("rehost");
    } finally {
      unregisterStatus();
    }
  });

  it("hands a busy local Agent to Update agents, which updates it once it rests with no second click", async () => {
    const binding = hmuxManagedBinding("local-busy", "ws-local");
    const localAgent = olderLocalAgent(binding);
    const paneId = `agent:${localAgent.id}`;
    updateMocks.update
      .mockResolvedValueOnce({ kind: "waiting", reason: "agent_working", message: "" })
      .mockResolvedValueOnce({ kind: "updated" });
    renderAgentPane(localAgent, { binding, sessionId: binding.sessionId });

    fireEvent.click(await findUpdateMenuItem());

    // The run asks for it, and the backend refuses for now: a note, not an
    // error, and the pane is not covered, since nothing replaces its Host.
    // The toast says what the run's row says: it waits for its turn.
    const waits = `${t("agents.update.state.working")}. ${t("agents.update.refreshNow")}`;
    await waitFor(() =>
      expect(toastMocks.show).toHaveBeenCalledWith(waits, { paneId }),
    );
    expect(screen.queryByText("다시 시작하는 중…")).toBeNull();
    await waitFor(() => expect(updateMocks.update).toHaveBeenCalledOnce());
    expect(getAgentUpdateRun().rows).toEqual([
      expect.objectContaining({ agentId: localAgent.id, state: expect.objectContaining({ kind: "waiting" }) }),
    ]);
    // No error about the update; the external-app catalog may toast its own.
    const errors = toastMocks.error.mock.calls.map(([text]) => String(text));
    expect(
      errors.filter(
        (text) =>
          text.includes(t("agents.update.state.working")) ||
          text.startsWith(t("agents.restart.finishFailed", { error: "" })),
      ),
    ).toEqual([]);
    expect(paneSignalMocks.requestManagedRecovery).not.toHaveBeenCalled();
    // The run has it in hand: the pane offers no second request.
    openPaneMenu();
    expect(await screen.findByRole("menuitem", { name: /^지금 다시 시작/ })).toBeTruthy();
    expect(screen.queryByRole("menuitem", { name: UPDATE_ITEM })).toBeNull();

    // The agent rests, its Host reports it, and the run asks again.
    updateMocks.host = { revision: "2", resting: { kind: "ready", scheduled: false } };
    await act(async () => updateMocks.wake?.());
    await waitFor(() => expect(updateMocks.update).toHaveBeenCalledTimes(2));
    await waitFor(() =>
      expect(getAgentUpdateRun().rows).toEqual([
        expect.objectContaining({ agentId: localAgent.id, state: { kind: "updated" } }),
      ]),
    );
    expect(isAgentUpdateRunning()).toBe(false);
  });

  it("holds Refresh back while the Update agents run restarts the agent", async () => {
    const binding = hmuxManagedBinding("local-restarting", "ws-local");
    const localAgent = olderLocalAgent(binding);
    const paneId = `agent:${localAgent.id}`;
    updateMocks.host = { revision: "1", resting: { kind: "ready", scheduled: false } };
    let finish!: (state: AgentUpdateRowState) => void;
    updateMocks.update.mockImplementationOnce(
      () => new Promise<AgentUpdateRowState>((resolve) => { finish = resolve; }),
    );
    const unregisterStatus = registerPaneActions({ owner: {},
      paneId,
      status: "attached",
      actions: {},
    });
    try {
      renderAgentPane(localAgent, { binding, sessionId: binding.sessionId });
      await waitFor(() =>
        expect(paneActionSnapshot(paneId)?.actions).toContain("refresh"),
      );
      fireEvent.click(await findUpdateMenuItem());
      await waitFor(() => expect(updateMocks.update).toHaveBeenCalledOnce());

      // Refresh would race the run's restart.
      await waitFor(() =>
        expect(paneActionSnapshot(paneId)?.actions).not.toContain("refresh"),
      );
      openPaneMenu();
      const refresh = await screen.findByRole("menuitem", { name: /^지금 다시 시작/ });
      expect(refresh.getAttribute("aria-disabled")).toBe("true");
      await act(async () => finish({ kind: "updated" }));
      expect(refreshMocks.resumeExactManagedAgentPane).not.toHaveBeenCalled();
    } finally {
      unregisterStatus();
    }
  });

  it("leaves an agent its update stopped to the pane's own repair, not the conversation chooser", async () => {
    const binding = hmuxManagedBinding("local-failed", "ws-local");
    const localAgent = olderLocalAgent(binding);
    updateMocks.host = { revision: "1", resting: { kind: "ready", scheduled: false } };
    updateMocks.update.mockResolvedValueOnce({ kind: "start_failed", cause: null });
    renderAgentPane(localAgent, { binding, sessionId: binding.sessionId });

    fireEvent.click(await findUpdateMenuItem());

    await waitFor(() =>
      expect(getAgentUpdateRun().stoppedAt).toBe(localAgent.id),
    );
    expect(paneSignalMocks.requestManagedRecovery).not.toHaveBeenCalled();
  });

  it("offers managed rehost from the pane binding without an Agent registry entry", async () => {
    const binding = hmuxManagedBinding("legacy-managed", "ws-local");
    useStore.setState({
      hmuxSessionMetadata: managedMetadata(
        binding.workspaceId,
        binding.sessionId,
        "compatible_old_healthy",
      ),
    });
    renderPane(`term:${binding.sessionId}`, {
      binding,
      cwd: "/repo",
      sessionId: binding.sessionId,
    });

    expect(await findRehostMenuItem(true)).toBeTruthy();
  });

  it("routes an old SSH managed pane through the remote journaled rehost", async () => {
    const binding = {
      schemaVersion: 1 as const,
      runtime: "hmux_managed_v1" as const,
      source: "ssh" as const,
      hostId: "host-1",
      sessionId: "remote-old",
      workspaceId: "ws-remote",
      createIdempotencyKey: "create-old",
      commandBridgeNonce: "bridge-old",
      stopFence: {
        runnerPrincipal: "principal",
        runnerInstance: "instance",
        channelEpoch: "7",
        hostInstanceId: "host-old",
        hostGeneration: "9",
        terminalEpoch: "terminal-old",
      },
    };
    const remoteAgent = remoteRehostAgent(binding);
    useStore.setState({
      agents: [remoteAgent],
      hmuxSessionMetadata: managedMetadata(
        binding.workspaceId,
        binding.sessionId,
        "compatible_old_healthy",
      ),
    });
    renderAgentPane(remoteAgent, { binding, sessionId: binding.sessionId });

    fireEvent.click(await findRehostMenuItem());
    await waitFor(() =>
      expect(buildRehostMocks.rehostManagedBuild).toHaveBeenCalledWith(
        remoteAgent.id,
        `agent:${remoteAgent.id}`,
      ),
    );
    expect(dialogMocks.ask).not.toHaveBeenCalled();
  });

  it.each([
    ["managed", "current_healthy", undefined],
    ["stale", "stale_transport", undefined],
    ["unknown", undefined, undefined],
    ["error", undefined, "error"],
  ] as const)(
    "keeps SSH Hmux %s rehost in the pane menu until explicit inspection",
    async (_case, metadataHealth, paneHealth) => {
      const binding = remoteHmuxManagedBinding(
        "remote-session",
        "ws-remote",
        "host-1",
        "bridge-1",
      );
      const remoteAgent = remoteRehostAgent(binding);
      useStore.setState({
        agents: [remoteAgent],
        hmuxSessionMetadata: metadataHealth
          ? managedMetadata(
              binding.workspaceId,
              binding.sessionId,
              metadataHealth,
            )
          : {},
      });
      if (paneHealth) {
        seedTestPaneHealth(`detached:agent:${remoteAgent.id}`, {
          state: paneHealth,
          reason: "transport unavailable",
          updatedAt: 1,
        });
      }
      renderAgentPane(remoteAgent, { binding, sessionId: binding.sessionId });

      expect(
        screen.queryByRole("button", { name: /지금 다시 시작/ }),
      ).toBeNull();
      const action = await findRehostMenuItem();
      expect(buildRehostMocks.rehostManagedBuild).not.toHaveBeenCalled();

      fireEvent.click(action);
      await waitFor(() =>
        expect(buildRehostMocks.rehostManagedBuild).toHaveBeenCalledOnce(),
      );
    },
  );

  it("runs the lazy SSH managed rehost from a terminal binding without Agent metadata", async () => {
    const binding = remoteHmuxManagedBinding(
      "remote-terminal",
      "ws-remote",
      "host-1",
      "bridge-1",
    );
    renderPane("term:remote-terminal", {
      binding,
      sessionId: binding.sessionId,
    });

    expect(buildRehostMocks.rehostManagedBuild).not.toHaveBeenCalled();
    const action = await findRehostMenuItem(true);
    expect(buildRehostMocks.rehostManagedBuild).not.toHaveBeenCalled();

    fireEvent.click(action);

    await waitFor(() =>
      expect(buildRehostMocks.rehostManagedBuild).toHaveBeenCalledWith(
        binding,
        "term:remote-terminal",
      ),
    );
  });

  it("routes completed SSH rehost repair through the shared action", async () => {
    const binding = remoteHmuxManagedBinding(
      "remote-terminal",
      "ws-remote",
      "host-1",
      "bridge-1",
    );
    renderPane("term:remote-terminal", {
      binding,
      sessionId: binding.sessionId,
    });

    fireEvent.click(await findRehostMenuItem(true));

    await waitFor(() =>
      expect(buildRehostMocks.rehostManagedBuild).toHaveBeenCalledWith(
        binding,
        "term:remote-terminal",
      ),
    );
    expect(dialogMocks.ask).not.toHaveBeenCalled();
  });

  it("updates a local Agent on an older Dure through the Update agents run", async () => {
    const binding = hmuxManagedBinding("local-old", "ws-local");
    const localAgent = olderLocalAgent(binding);
    updateMocks.host = { revision: "1", resting: { kind: "ready", scheduled: false } };
    renderAgentPane(localAgent, { binding, sessionId: binding.sessionId });
    fireEvent.click(await findUpdateMenuItem());
    // The run asks with its row: this agent, from its release to the
    // installed one.
    await waitFor(() =>
      expect(updateMocks.update).toHaveBeenCalledExactlyOnceWith(
        expect.objectContaining({
          agentId: localAgent.id,
          sessionId: binding.sessionId,
          name: localAgent.name,
          fromVersion: "0.2.142",
          toVersion: "0.2.151",
        }),
      ),
    );
    await waitFor(() =>
      expect(getAgentUpdateRun().rows).toEqual([
        expect.objectContaining({ agentId: localAgent.id, state: { kind: "updated" } }),
      ]),
    );
    expect(buildRehostMocks.rehostManagedBuild).not.toHaveBeenCalled();
    expect(dialogMocks.ask).not.toHaveBeenCalled();
  });

  it("offers no update for a local Agent whose Host can't be reached: Refresh is enough", async () => {
    const binding = hmuxManagedBinding("local-old", "ws-local");
    const localAgent = olderLocalAgent(binding);
    // Its backend's probe found no live Host there.
    seedAgentHostBuild(localAgent, { kind: "stopped" });
    useStore.setState({
      hmuxSessionMetadata: managedMetadata(
        binding.workspaceId,
        binding.sessionId,
        "stale_transport",
      ),
    });
    renderAgentPane(localAgent, { binding, sessionId: binding.sessionId });
    openPaneMenu();

    expect(await screen.findByRole("menuitem", { name: /^지금 다시 시작/ })).toBeTruthy();
    expect(screen.queryByRole("menuitem", { name: UPDATE_ITEM })).toBeNull();
    expect(screen.queryByRole("menuitem", { name: "현재 빌드로 다시 시작" })).toBeNull();
  });

  it("keeps an observer-bound standalone rehost only in the pane menu", async () => {
    const binding = hmuxLocalBinding("standalone-observer", "ws-local");
    useStore.setState({
      hmuxSessionMetadata: {
        [hmuxSessionMetadataKey(binding.workspaceId, binding.sessionId)]: {
          sessionId: binding.sessionId,
          workspaceId: binding.workspaceId,
          sessionClass: "standalone",
          lifecycle: "ready",
          health: "stale_transport",
          terminalEpoch: "1",
          outputSeq: "0",
          capabilities: [],
        },
      },
    });
    renderPane("term:observer", {
      binding,
      sessionId: binding.sessionId,
    });

    expect(
      screen.queryByRole("button", { name: /터미널 다시 시작/ }),
    ).toBeNull();
    expect(await findRehostMenuItem(true)).toBeTruthy();
  });

  it("hides the hmux badge for a managed pane (인라인 TUI가 곧 managed 표시)", () => {
    const binding = hmuxManagedBinding("agent-xy", "ws-1");
    const agent = makeAgent({
      id: "agent-xy",
      sessionId: binding.sessionId,
      runtimeBinding: binding,
    });
    useStore.setState({
      agents: [agent],
      hmuxSessionMetadata: managedMetadata(
        binding.workspaceId,
        binding.sessionId,
        "current_healthy",
      ),
    });
    renderAgentPane(agent);
    // 정체성 배지(세션 이름) 없음 — managed pane은 깔끔하게. 닫기 버튼은 유지.
    expect(screen.queryByText("codex-1")).toBeNull();
    expect(screen.getByRole("button", { name: "닫기" })).toBeTruthy();
  });

  it("uses the Agent authority when stale pane runtime parameters report an error", async () => {
    const binding = hmuxManagedBinding("agent-current", "ws-current");
    const agent = makeAgent({
      id: "agent-zz",
      sessionId: binding.sessionId,
      runtimeBinding: binding,
    });
    useStore.setState({
      agents: [agent],
      hmuxSessionMetadata: managedMetadata(
        binding.workspaceId,
        binding.sessionId,
        "stale_transport",
      ),
    });
    seedTestPaneHealth("detached:agent:agent-zz", {
      state: "error",
      reason: "structured terminal reconnect exhausted",
      updatedAt: 1,
    });
    renderAgentPane(agent, {
		agentId: "stale-agent",
      binding: {
        runtime: "hmux_managed_v1",
        sessionId: "stale-session",
        workspaceId: "stale-workspace",
      },
    });
    // Hard pane failures keep the compact label; session details stay in title.
    const stuck = screen.getByText("연결 오류");
    const hint = await hoverHint(stuck);
    expect(hint).toContain("codex-1");
    expect(hint).toContain("이유: structured terminal reconnect exhausted");
  });

  it("presents the credential replacement gap as connecting instead of an error", () => {
    const binding = hmuxManagedBinding("agent-switching", "ws-1");
    const switchingAgent = makeAgent({
      id: "agent-switching",
      name: "switching-agent",
      worktreePath: "/repo/.worktrees/switching-agent",
      branch: "agent/switching-agent",
      sessionId: binding.sessionId,
      runtimeBinding: binding,
    });
    useStore.setState({
      agents: [switchingAgent],
      hmuxSessionMetadata: managedMetadata(
        binding.workspaceId,
        binding.sessionId,
        "stale_transport",
      ),
    });
    const endTransition = beginManagedCredentialSwitchTransition(switchingAgent.id);
    try {
      renderAgentPane(switchingAgent, { binding, sessionId: binding.sessionId });

      expect(screen.queryByText("연결 오류")).toBeNull();
      expect(
        screen.queryByRole("button", { name: "화면 새로고침" }),
      ).toBeNull();
    } finally {
      act(() => endTransition());
    }
  });
});


it("projects Host progress attention without changing lifecycle or taking focus", () => {
  const sessionId = "progress-session";
  const state = {
    terminalEpoch: "epoch", revision: "2", observedThroughOutputSeq: "0",
    lifecycle: "running" as const, activity: "working" as const, attention: "none" as const,
    source: "provider_event" as const,
    progress: { report: { source_id: "driver", sequence: "1", phase: "thinking" as const, turn_id: "turn", message_turns: [] }, last_activity_unix_ms: "1", quiet_threshold_ms: "300000", progress_unconfirmed: true },
  };
  useStore.setState({ sessionAgentRuntimeState: { [sessionId]: state } });
  const binding = hmuxManagedBinding(sessionId, "progress-workspace");
  const agent = makeAgent({ id: "progress-agent", branch: "agent/progress", sessionId, runtimeBinding: binding });
  useStore.setState({ agents: [agent] });
  renderAgentPane(agent, { binding });
  expect(screen.getByText(t("agents.progress.unconfirmed"))).toBeTruthy();
  const focused = document.activeElement;
  act(() => useStore.getState().setSessionAgentRuntimeState(sessionId, { ...state, revision: "3", progress: { ...state.progress, progress_unconfirmed: false } }));
  expect(screen.queryByText(t("agents.progress.unconfirmed"))).toBeNull();
  expect(document.activeElement).toBe(focused);
  expect(useStore.getState().sessionAgentRuntimeState[sessionId].activity).toBe("working");
});

describe("popout Return action in pane header", () => {
  it("shows Return in pane actions only when the workspace provides a popout return handler", async () => {
    const props = paneProps("term:popout", { cwd: "/repo" }, "terminal");
    const onReturn = vi.fn();
    const roleStore = new TerminalPresentationRoleStore();

    const { rerender } = render(<PaneChrome {...props} />);
    expect(
      screen.queryByRole("button", { name: t("workspace.popout.returnAction") }),
    ).toBeNull();

    const parentPointerDown = vi.fn();
    const parentClick = vi.fn();
    rerender(
      <WorkspaceRuntimeProvider
        desktopId="popout-1"
        active
        presentationRoleStore={roleStore}
        commitLayout={() => true}
        returnPopoutWindow={onReturn}
      >
        <div onPointerDown={parentPointerDown} onClick={parentClick}>
          <PaneChrome {...props} />
        </div>
      </WorkspaceRuntimeProvider>,
    );

    const button = screen.getByRole("button", {
      name: t("workspace.popout.returnAction"),
    });
    expect(await hoverHint(button)).toBe(t("workspace.popout.returnHint"));

    fireEvent.pointerDown(button);
    fireEvent.click(button);

    expect(onReturn).toHaveBeenCalledOnce();
    expect(parentPointerDown).not.toHaveBeenCalled();
    expect(parentClick).not.toHaveBeenCalled();
  });

  it("shows one Return per popout window in the top-left pane and names the count and target Space when split", async () => {
    const previousDesktopId = workspaceRuntimeMocks.desktopId;
    workspaceRuntimeMocks.desktopId = "popout-1";
    useStore.setState({
      spaces: [
        { id: "main-1", name: "Main" },
        { id: "popout-1", name: "cmd.exe", kind: "popout", originSpaceId: "main-1" },
      ],
    });
    const onReturn = vi.fn();
    const roleStore = new TerminalPresentationRoleStore();
    let dock!: DockviewApi;

    try {
      render(
        <WorkspaceRuntimeProvider
          desktopId="popout-1"
          active
          presentationRoleStore={roleStore}
          commitLayout={() => true}
          returnPopoutWindow={onReturn}
        >
          <DockviewReact
            components={{ content: () => null }}
            defaultTabComponent={PaneChrome}
            onReady={({ api }) => {
              dock = api;
            }}
          />
        </WorkspaceRuntimeProvider>,
      );

      act(() => {
        dock.layout(900, 600);
        dock.addPanel({ id: "term:first", component: "content" });
        dock.addPanel({
          id: "term:second",
          component: "content",
          position: { referencePanel: "term:first", direction: "right" },
        });
      });

      const first = dock.getPanel("term:first")!;
      const second = dock.getPanel("term:second")!;

      const firstReturn = within(first.group.element).getByRole("button", {
        name: t("workspace.popout.returnAction"),
      });
      expect(
        within(second.group.element).queryByRole("button", {
          name: t("workspace.popout.returnAction"),
        }),
      ).toBeNull();
      expect(await hoverHint(firstReturn)).toBe(
        t("workspace.popout.returnPanesToSpace", { count: 2, space: "Main" }),
      );

      // Maximizing the second pane moves the window's single Return onto it.
      act(() => {
        second.api.maximize();
      });
      const maximizedReturn = within(second.group.element).getByRole("button", {
        name: t("workspace.popout.returnAction"),
      });
      expect(
        within(first.group.element).queryByRole("button", {
          name: t("workspace.popout.returnAction"),
        }),
      ).toBeNull();
      expect(await hoverHint(maximizedReturn)).toBe(
        t("workspace.popout.returnPanesToSpace", { count: 2, space: "Main" }),
      );

      // Restoring and closing the second pane reverts to the single-pane tooltip.
      act(() => {
        dock.exitMaximizedGroup();
        second.api.close();
      });
      const singleReturn = within(first.group.element).getByRole("button", {
        name: t("workspace.popout.returnAction"),
      });
      expect(await hoverHint(singleReturn)).toBe(t("workspace.popout.returnHint"));
    } finally {
      workspaceRuntimeMocks.desktopId = previousDesktopId;
    }
  });
});

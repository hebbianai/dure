import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  attentionState: { episodes: {} } as Record<string, unknown>,
  attentionSubscribe: vi.fn(),
  watchDirectConversations: vi.fn(() => () => {}),
  ownsLimit: vi.fn(),
  inspect: vi.fn(),
  refreshAgentRecovery: vi.fn(),
  getCurrentWebviewWindow: vi.fn(() => ({ label: "main" })),
  getDockview: vi.fn(),
  isAlertingWindow: vi.fn(async () => true),
  mountedDockviewEntries: vi.fn(),
  notifyPrefs: vi.fn(),
  pushAgentNotification: vi.fn(),
  systemNotify: vi.fn(),
  systemWithdraw: vi.fn(),
  storeState: {
    activeSpaceId: "desktop-a",
    agents: [{ id: "agent-a", name: "Codex", projectId: "project-a" }] as Array<
      { id: string; name: string; projectId: string } & Record<string, unknown>
    >,
    layouts: {},
    notifyPrefs: {} as Record<string, unknown>,
    spaces: [{ id: "desktop-a", name: "Desktop A" }],
    projects: [{ id: "project-a", name: "Workspace" }],
    sessionAgentRuntimeState: {} as Record<string, unknown>,
    sessionAgent: {} as Record<string, string | null>,
    sshHosts: [] as unknown[],
    structuredAgentRuntimeTiers: {} as Record<string, Record<string, unknown>>,
  },
}));

vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: mocks.getCurrentWebviewWindow,
}));
vi.mock("@/lib/agents/agentRecoveryWaitRuntime", () => ({
  agentRecoveryBackendProfileId: vi.fn(() => "local"),
  refreshAgentRecovery: mocks.refreshAgentRecovery,
}));
vi.mock("@/lib/ipc/dureAgentRuntime", () => ({
  createDureAgentRuntimeClient: () => ({ inspect: mocks.inspect }),
}));
vi.mock("@/lib/ipc/dureAccountRecovery", () => ({
  createAccountRecoveryClient: () => ({ ownsLimit: mocks.ownsLimit }),
}));
vi.mock("@/lib/agents/agentAttentionStore", () => ({
  listedDisplayStates: (state: { displayStates?: Record<string, string> }) =>
    state.displayStates ?? {},
  useAgentAttention: {
    subscribe: mocks.attentionSubscribe,
    getState: () => mocks.attentionState,
  },
}));
vi.mock("@/lib/agents/agentDisplayName", () => ({
  agentDisplayName: (agent: { name: string }) => agent.name,
}));
vi.mock("@/lib/i18n", () => ({
  currentLang: () => "en",
  t: (value: string, values?: Record<string, string>) =>
    values ? `${value} ${JSON.stringify(values)}` : value,
}));
vi.mock("@/lib/settings/notify", () => ({
  notifyPrefs: mocks.notifyPrefs,
  systemNotify: mocks.systemNotify,
  systemWithdraw: mocks.systemWithdraw,
}));
vi.mock("@/lib/ipc/notifications", () => ({
  pushAgentNotification: mocks.pushAgentNotification,
}));
vi.mock("@/lib/workspace/dock/dockRegistry", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/workspace/dock/dockRegistry")>()),
  getDockview: mocks.getDockview,
  mountedDockviewEntries: mocks.mountedDockviewEntries,
}));
vi.mock("@/lib/team/direct/appDirectConversations", () => ({
  directConversations: () => ({
    getState: () => ({ rows: [], sources: [] }),
    subscribe: () => () => {},
    workspaceOf: () => undefined,
  }),
  watchDirectConversations: mocks.watchDirectConversations,
}));
vi.mock("@/lib/workspace/window/alertingWindow", () => ({
  isAlertingWindow: mocks.isAlertingWindow,
}));
vi.mock("@/store", () => ({
  useStore: { getState: () => mocks.storeState },
}));

import {
  diffEpisodeBumps,
  episodeNotificationBody,
  installAgentAttentionNotifier,
  notifyAgentEvent,
  notifyAgentExited,
} from "@/lib/agents/agentAttentionNotifier";
import type { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentRecoveryBackendProfileId } from "@/lib/agents/agentRecoveryWaitRuntime";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { managedAgentFixture } from "@/test/agentFixtures";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { windowChatViews } from "@/lib/team/chatViews";

function mountedPane(panelId: string, component = "agent", params: Record<string, unknown> = { agentRef: { agentId: "agent-a" } }) {
  const panel = { id: panelId, params, api: { component, getParameters: () => params, isActive: true, isVisible: true } };
  return { panels: [panel], getPanel: (id: string) => id === panelId ? panel : undefined };
}

const stops: Array<() => void> = [];
function installNotifier(): () => void {
  const stop = installAgentAttentionNotifier();
  stops.push(stop);
  return stop;
}

afterEach(() => {
  while (stops.length > 0) stops.pop()?.();
});

beforeEach(() => {
  vi.clearAllMocks();
  mocks.attentionState = { episodes: {} };
  // A new main window opens on Work; these cases act on the Spaces deck.
  useWindowSidebarStore.getState().setTab("spaces");
  vi.stubGlobal("document", { hasFocus: () => true });
  mocks.isAlertingWindow.mockResolvedValue(true);
  mocks.inspect.mockRejectedValue(new Error("backend unavailable"));
  const api = mountedPane("agent:agent-a");
  mocks.getDockview.mockReturnValue(api);
  mocks.mountedDockviewEntries.mockReturnValue([["desktop-a", api]]);
  mocks.storeState.layouts = {};
  mocks.storeState.notifyPrefs = {
    enabled: true,
    approvalRequired: true,
    agentExited: true,
    agentMessage: true,
    suppressWhenVisible: false,
  };
  mocks.storeState.sessionAgentRuntimeState = {};
  mocks.storeState.sessionAgent = {};
  mocks.storeState.structuredAgentRuntimeTiers = {};
  mocks.storeState.agents = [{ id: "agent-a", name: "Codex", projectId: "project-a" }];
  mocks.notifyPrefs.mockReturnValue({
    enabled: true,
    approvalRequired: true,
    agentExited: true,
    agentMessage: true,
    suppressWhenVisible: false,
  });
  mocks.systemNotify.mockResolvedValue({ accepted: true });
  mocks.pushAgentNotification.mockResolvedValue(undefined);
});

describe("phone push delivery", () => {
  it("forwards the Host event while desktop notifications are disabled and no phone is attached", () => {
    mocks.notifyPrefs.mockReturnValue({ enabled: false });
    notifyAgentEvent("agent-a", "approval", "Private terminal content", {
      eventId: "hmux:session-a:terminal-a:approval:4",
    });
    expect(mocks.pushAgentNotification).toHaveBeenCalledWith({
      kind: "approval",
      eventId: "hmux:session-a:terminal-a:approval:4",
    }, undefined, undefined);
    expect(mocks.systemNotify).not.toHaveBeenCalled();
  });

  it("does not suppress the phone's question because its desktop pane is visible", () => {
    mocks.notifyPrefs.mockReturnValue({ enabled: true, approvalRequired: true, suppressWhenVisible: true });
    notifyAgentEvent("agent-a", "input", "Private terminal content", {
      eventId: "hmux:session-a:terminal-a:input:4",
    });
    expect(mocks.pushAgentNotification).toHaveBeenCalledWith({
      kind: "input",
      eventId: "hmux:session-a:terminal-a:input:4",
    }, undefined, undefined);
    expect(mocks.systemNotify).not.toHaveBeenCalled();
  });

  it("names the agent by the key the phone lists it under, so a tap opens it", () => {
    mocks.storeState.agents = [
      {
        id: "agent-a",
        name: "Codex",
        projectId: "project-a",
        sessionId: "pane-session-a",
        runtimeBinding: { runtime: "hmux_managed_v1", sessionId: "managed_0123abcd" },
      },
      {
        id: "agent-chat",
        name: "Claude",
        projectId: "project-a",
        provider: "claude",
        sessionId: "pane-session-b",
        interactionProfile: { kind: "structured_protocol", backendProfileId: "local" },
      },
    ];
    notifyAgentEvent("agent-a", "approval", "Approval", { eventId: "event-a" });
    notifyAgentEvent("agent-chat", "approval", "Approval", { eventId: "event-b" });
    expect(mocks.pushAgentNotification.mock.calls).toEqual([
      [{ kind: "approval", eventId: "event-a", sessionId: "managed_0123abcd" }, undefined, undefined],
      [{ kind: "approval", eventId: "event-b", sessionId: "agent-chat" }, "claude", undefined],
    ]);
  });

  it("names the Host an agent runs on through its own backend, whose phone hub may tell the phone first", () => {
    const binding = { runtime: "hmux_managed_v1", source: "ssh", hostId: "ssh:build-box" };
    mocks.storeState.agents = [
      {
        id: "agent-a",
        name: "Codex",
        projectId: "project-a",
        sessionId: "session-a",
        runtimeBinding: { ...binding, sessionId: "managed_a", backendProfileId: "build" },
      },
      {
        id: "agent-b",
        name: "Codex",
        projectId: "project-a",
        sessionId: "session-b",
        runtimeBinding: { ...binding, sessionId: "managed_b" },
      },
      // A Chat agent of no project here is where its backend is.
      {
        id: "agent-c",
        name: "Codex",
        projectId: "agent-c",
        sessionId: "session-c",
        interactionProfile: { kind: "structured_protocol", backendProfileId: "build" },
      },
    ];
    const remote = { host: "build.example.test", port: 22, user: "dure" };
    mocks.storeState.sshHosts = [{ id: "ssh:build-box", ...remote }];
    useBackendCompatibilityStore.setState({
      profiles: [
        testDureBackendProfile("build", "ssh", {
          target: { source: "ssh", hostId: "build", appHostId: "ssh:build-box", remote },
        }),
      ],
    });
    notifyAgentEvent("agent-a", "approval", "Approval", { eventId: "event-a" });
    notifyAgentEvent("agent-b", "approval", "Approval", { eventId: "event-b" });
    notifyAgentEvent("agent-c", "approval", "Approval", { eventId: "event-c" });
    useBackendCompatibilityStore.setState({ profiles: [] });
    expect(mocks.pushAgentNotification.mock.calls.map(([, , onHost]) => onHost)).toEqual([
      { boxId: "ssh:build-box", profileId: "build" },
      undefined,
      { boxId: "ssh:build-box", profileId: "build" },
    ]);
  });

  it("names only the current unmuted Chat permission with the same event id", () => {
    const interactionSessionId = "chat-1";
    const agent = { id: "agent-a", name: "Claude", projectId: "project-a", provider: "claude",
      interactionProfile: { kind: "structured_protocol", backendProfileId: "local", interactionSessionId } };
    mocks.storeState.agents = [agent];
    const notify = (attentionId: string, kind: "approval" | "input" = "approval", session = interactionSessionId) => {
      const activity = { agentId: agent.id, attention: kind === "approval" ? "approval_required" : "input_required",
        interactionSessionId: session, attentionId };
      mocks.storeState.structuredAgentRuntimeTiers = { local: { [agent.id]: activity } };
      void notifyAgentEvent(agent.id, kind, "Private", { eventId: attentionId });
    };
    notify("ask");
    notify("question", "input");
    notify("other", "approval", "chat-2");
    notify("bad/id");
    notify("files");
    mocks.storeState.agents = [{ ...agent, notificationsMuted: true }];
    notify("muted");
    expect(mocks.pushAgentNotification.mock.calls.map(([event]) => event)).toEqual([
      { kind: "approval", eventId: "ask", sessionId: agent.id, chatApproval: { interactionSessionId, requestId: "ask" } },
      { kind: "input", eventId: "question", sessionId: agent.id },
      ...["other", "bad/id"].map((eventId) => ({ kind: "approval", eventId, sessionId: agent.id })),
      { kind: "approval", eventId: "files", sessionId: agent.id, chatApproval: { interactionSessionId, requestId: "files" } },
    ]);
  });

  it("names the pending approval only where the alert's two answers are both offered", () => {
    const runtime = (choices: string[]) => ({
      terminalEpoch: "7",
      lifecycle: "running",
      attention: "approval_required",
      attentionId: "attention-3",
      approvalRequest: { toolName: "Bash", summary: "git push", choices, dialogName: "approve Bash: git push" },
    });
    mocks.storeState.agents = [{
      id: "agent-a",
      name: "Codex",
      projectId: "project-a",
      sessionId: "pane-session-a",
      runtimeBinding: { runtime: "hmux_managed_v1", sessionId: "managed_0123abcd" },
    }];
    for (const [choices, kind] of [
      [["approve", "approve_always", "deny"], "approval"],
      [["approve"], "approval"],
      // Its dialog is not on the terminal.
      [[], "approval"],
      [["approve", "deny"], "input"],
      [["approve", "deny"], "failure"],
    ] as const) {
      mocks.storeState.sessionAgentRuntimeState = { "pane-session-a": runtime([...choices]) };
      notifyAgentEvent("agent-a", kind, "Body", { eventId: `event-${kind}-${choices.length}` });
    }
    expect(mocks.pushAgentNotification.mock.calls.map(([event]) => event.approval)).toEqual([
      { attentionId: "attention-3", terminalEpoch: "7" },
      undefined,
      undefined,
      undefined,
      undefined,
    ]);
    // Identity only: what the agent asked stays on this computer.
    expect(JSON.stringify(mocks.pushAgentNotification.mock.calls)).not.toContain("git push");
  });

  it("leaves phone delivery to an exact event identity", () => {
    notifyAgentEvent("agent-a", "approval", "Approval");
    expect(mocks.pushAgentNotification).not.toHaveBeenCalled();
  });
});

describe("notifyAgentExited", () => {
  it("checks a live child in an unregistered folder for rest before announcing its exit", async () => {
    const actual = await vi.importActual<typeof import("@/lib/agents/agentRecoveryWaitRuntime")>(
      "@/lib/agents/agentRecoveryWaitRuntime",
    );
    vi.mocked(agentRecoveryBackendProfileId).mockImplementationOnce(actual.agentRecoveryBackendProfileId);
    mocks.storeState.agents = [{
      ...managedAgentFixture({ id: "child", provider: "codex" }),
      projectId: "child", runParent: { agentId: "lead" },
      canonicalSpawn: { schemaVersion: 1, operationId: "run-child", backendProfileId: "local" },
    }];
    mocks.inspect.mockResolvedValue({ state: "dormant", restingSinceMs: 5 });
    await notifyAgentExited("child");
    expect(mocks.inspect).toHaveBeenCalledWith("child");
    expect(mocks.systemNotify).not.toHaveBeenCalled();
    expect(mocks.refreshAgentRecovery).toHaveBeenCalledTimes(2);
  });

  it.each(["dormant", "transitioning"])("tells nothing of an agent its backend stopped, now %s, and reads who rests", async (state) => {
    mocks.inspect.mockResolvedValue({ state });
    await notifyAgentExited("agent-a");
    expect(mocks.systemNotify).not.toHaveBeenCalled();
    expect(mocks.refreshAgentRecovery).toHaveBeenCalledTimes(2);
  });

  it("tells an exit from the window that shows the app's alerts only", async () => {
    mocks.isAlertingWindow.mockResolvedValueOnce(false);
    await notifyAgentExited("agent-a");
    mocks.isAlertingWindow.mockRejectedValueOnce(new Error("windows unavailable"));
    await notifyAgentExited("agent-a");
    expect(mocks.systemNotify).not.toHaveBeenCalled();
    // Every window lists its agents itself, so each asks who rests now.
    expect(mocks.refreshAgentRecovery).toHaveBeenCalledTimes(2);

    await notifyAgentExited("agent-a");
    expect(mocks.systemNotify).toHaveBeenCalledOnce();
    expect(mocks.systemNotify).toHaveBeenCalledWith(
      "Codex · Workspace",
      "app.notifications.agentProcessExited",
      expect.anything(),
    );
  });
});

describe("episodeNotificationBody", () => {
  it("names a failed turn, an approval and a question separately", () => {
    expect(episodeNotificationBody("failure")).toBe("agents.chat.lifecycle.turn_failed");
    expect(episodeNotificationBody("approval")).toBe("agents.attention.approvalNeeded");
    expect(episodeNotificationBody("input")).toBe("agents.chat.questionRequired");
  });

  it("names a sign-out apart from an approval or a question", () => {
    const signIn = episodeNotificationBody("signIn");
    expect(signIn).not.toBe(episodeNotificationBody("approval"));
    expect(signIn).not.toBe(episodeNotificationBody("input"));
  });

  it("names what a Chat's queued prompt waits on, as its composer does (#3475)", () => {
    const body = (wait: { kind: string; code?: string; check?: string }) =>
      episodeNotificationBody("failure", wait);
    // The session's own login, never by its code.
    expect(body({ kind: "login", code: "codex_app_server_credential_unavailable" })).toBe(
      "agents.runtime.keptLogin.signedOut",
    );
    expect(body({ kind: "login", code: "managed_provider_credential_stale" })).toBe(
      'agents.chat.resumeLoginChanged {"reason":"agents.runtime.keptLogin.stale"}',
    );
    expect(body({ kind: "resume", code: "claude_conversation_attach_failed" })).toBe("sessions.recovery.ended");
    // A person's fix says so, and then the Resume after it.
    expect(body({ kind: "person", code: "managed_provider_request_invalid" })).toBe("agents.chat.waitsForFix");
    // A kind this app doesn't know and a login it doesn't word read as
    // today, and so does a backend that sends no wait.
    for (const wait of [{ kind: "future_kind" }, { kind: "login", code: "future_reason" }, { kind: "login" }]) {
      expect(body(wait)).toBe("agents.chat.lifecycle.turn_failed");
    }
    expect(episodeNotificationBody("failure", undefined)).toBe("agents.chat.lifecycle.turn_failed");
    // Only an error says it: an approval the same Chat waits on reads as one.
    expect(episodeNotificationBody("approval", { kind: "resume" })).toBe("agents.attention.approvalNeeded");
  });

  it("announces a Chat's error with what its queued prompt waits on, read with the episode", async () => {
    let subscription:
      | ((state: Record<string, Record<string, unknown>>) => void)
      | undefined;
    mocks.attentionSubscribe.mockImplementation((callback) => {
      subscription = callback;
      return () => undefined;
    });
    mocks.ownsLimit.mockResolvedValue(false);
    const interactionProfile = {
      schemaVersion: 1,
      kind: "structured_protocol",
      backendProfileId: "local",
      interactionSessionId: "interaction-a",
    };
    mocks.storeState.agents = [{ id: "agent-a", name: "Codex", projectId: "project-a", interactionProfile }];
    const reading = {
      agentId: "agent-a",
      interactionSessionId: "interaction-a",
      lifecycle: "running",
      activity: "waiting",
      attention: "error",
      attentionId: "wait:resume:message-1",
      timelineEpoch: "timeline-1",
      turnCompletedSequence: "0",
      wait: { kind: "resume" },
    };
    mocks.storeState.structuredAgentRuntimeTiers = { local: { "agent-a": reading } };
    installNotifier();
    const eventId = "hmux:interaction-a:timeline-1:error:wait:resume:message-1";
    subscription?.({
      episodes: { "agent-a": 1 },
      episodeKinds: { "agent-a": "failure" },
      displayStates: { "agent-a": "error" },
      episodeIds: { "agent-a": eventId },
    });
    // A later reading while the limit lookup answers says nothing of this episode.
    mocks.storeState.structuredAgentRuntimeTiers = { local: { "agent-a": { ...reading, wait: undefined } } };
    await vi.waitFor(() => expect(mocks.systemNotify).toHaveBeenCalledOnce());
    expect(mocks.systemNotify).toHaveBeenCalledWith("Codex · Workspace", "sessions.recovery.ended", expect.objectContaining({ eventId }));
  });
});

describe("diffEpisodeBumps", () => {
  it("returns only agents whose episode increased", () => {
    expect(
      diffEpisodeBumps(
        { a: 1, b: 2 },
        { a: 2, b: 2, c: 1 },
      ),
    ).toEqual(["a", "c"]);
  });

  it("returns nothing when episodes are unchanged", () => {
    expect(diffEpisodeBumps({ a: 3 }, { a: 3 })).toEqual([]);
  });
});

describe("desktop notification policy", () => {
  it("uses approvalRequired independently of exit and message alerts", async () => {
    mocks.notifyPrefs.mockReturnValue({ enabled: true, approvalRequired: false, agentExited: true, agentMessage: true });
    for (const kind of ["approval", "input", "signIn", "failure"] as const) {
      const receipt = await notifyAgentEvent("agent-a", kind, "Waiting", { eventId: kind });
      expect(receipt.desktop).toEqual({ status: "disabled" });
    }
    expect(mocks.systemNotify).not.toHaveBeenCalled();
    mocks.notifyPrefs.mockReturnValue({ enabled: true, approvalRequired: true, agentExited: false, agentMessage: false });
    expect((await notifyAgentEvent("agent-a", "approval", "Waiting", { eventId: "next" })).desktop)
      .toEqual({ status: "shown" });
  });

  it("prefers an actual mounted Agent pane over a stale preferred saved Space", () => {
    const api = mountedPane("moved-slot");
    mocks.mountedDockviewEntries.mockReturnValue([["desktop-b", api]]);
    mocks.storeState.layouts = { "desktop-a": { panels: { "moved-slot": { contentComponent: "agent", params: { agentRef: { agentId: "agent-a" } } } } } };
    notifyAgentEvent("agent-a", "approval", "Approval needed", { eventId: "moved-notification" });
    expect(mocks.systemNotify).toHaveBeenCalledWith("Codex · Workspace", "Approval needed", {
      eventId: "moved-notification",
      target: { kind: "pane", desktopId: "desktop-b", panelId: "moved-slot", windowLabel: "main", agent: "agent-a" },
    });
  });

  it.each(["slot", "launcher:old", "term:old", "agent:old"])("routes attention to the current Agent pane %s", (panelId) => {
    const api = mountedPane(panelId);
    mocks.mountedDockviewEntries.mockReturnValue([["desktop-b", api]]);
    notifyAgentEvent("agent-a", "approval", "Approval needed", { eventId: `attention-${panelId}` });
    expect(mocks.systemNotify).toHaveBeenCalledWith("Codex · Workspace", "Approval needed", {
      eventId: `attention-${panelId}`,
      target: { kind: "pane", desktopId: "desktop-b", panelId, windowLabel: "main", agent: "agent-a" },
    });
  });

  it("suppresses attention for a visible Agent in a neutral slot", () => {
    const api = mountedPane("visible-slot");
    mocks.getDockview.mockReturnValue(api);
    mocks.mountedDockviewEntries.mockReturnValue([["desktop-a", api]]);
    mocks.notifyPrefs.mockReturnValue({ enabled: true, approvalRequired: true, suppressWhenVisible: true });
    notifyAgentEvent("agent-a", "approval", "Approval needed", { eventId: "visible-neutral" });
    expect(mocks.systemNotify).not.toHaveBeenCalled();
  });

  it.each(["agent", "terminal", "launcher"])("does not suppress or target attention using changed %s content at an old Agent ID", (component) => {
    const api = mountedPane("agent:agent-a", component, { agentRef: null });
    mocks.getDockview.mockReturnValue(api);
    mocks.mountedDockviewEntries.mockReturnValue([["desktop-a", api]]);
    mocks.storeState.layouts = { "desktop-a": { panels: { "agent:agent-a": { contentComponent: "agent", params: {} } } } };
    mocks.notifyPrefs.mockReturnValue({ enabled: true, approvalRequired: true, suppressWhenVisible: true });
    notifyAgentEvent("agent-a", "approval", "Approval needed", { eventId: `changed-${component}` });
    expect(mocks.systemNotify).toHaveBeenCalledWith("Codex · Workspace", "Approval needed", {
      eventId: `changed-${component}`,
      target: { kind: "work", agent: "agent-a", windowLabel: "main" },
    });
  });

  type EpisodeState = Pick<
    ReturnType<typeof useAgentAttention.getState>,
    "episodes" | "episodeKinds" | "episodeIds" | "displayStates"
  >;
  type EpisodeSubscription = (
    state: EpisodeState,
    previous: { episodes: Record<string, number> },
  ) => void;

  it("raises no alert, on the desktop or the phone, for a finished turn by itself (#3124)", () => {
    let subscription: EpisodeSubscription | undefined;
    mocks.attentionSubscribe.mockImplementation((callback) => {
      subscription = callback;
      return () => undefined;
    });
    installNotifier();
    subscription?.(
      {
        episodes: { "agent-a": 1 },
        episodeKinds: { "agent-a": "done" },
        displayStates: { "agent-a": "waiting" },
        episodeIds: { "agent-a": "hmux:session-a:terminal-a:turn:1" },
      },
      { episodes: {} },
    );
    // Nor an episode whose kind is not known yet: a finished turn is its default.
    subscription?.(
      { episodes: { "agent-a": 2 }, episodeKinds: {}, episodeIds: {}, displayStates: {} },
      { episodes: { "agent-a": 1 } },
    );
    expect(mocks.systemNotify).not.toHaveBeenCalled();
    expect(mocks.pushAgentNotification).not.toHaveBeenCalled();
  });

  it.each(["limit", "other", "unavailable"])("checks the exact failure before either alert (%s)", async (result) => {
    let subscription: EpisodeSubscription | undefined;
    mocks.attentionSubscribe.mockImplementation((callback) => {
      subscription = callback;
      return () => undefined;
    });
    if (result === "unavailable") mocks.ownsLimit.mockRejectedValueOnce(new Error("offline"));
    else mocks.ownsLimit.mockResolvedValueOnce(result === "limit");
    installNotifier();
    const eventId = "hmux:agent-a:session:timeline:attention:failure";
    subscription?.({
      episodes: { "agent-a": 1 },
      episodeKinds: { "agent-a": "failure" },
      displayStates: { "agent-a": "working" },
      episodeIds: { "agent-a": eventId },
    }, { episodes: {} });
    expect(mocks.ownsLimit).toHaveBeenCalledWith("agent-a", eventId);
    await Promise.resolve();
    await Promise.resolve();
    const alerts = result === "limit" ? 0 : 1;
    expect(mocks.systemNotify).toHaveBeenCalledTimes(alerts);
    expect(mocks.pushAgentNotification).toHaveBeenCalledTimes(alerts);
    if (alerts) {
      const [event] = mocks.pushAgentNotification.mock.calls[0];
      expect(event).toMatchObject({ kind: "failure", eventId });
      expect(event).not.toHaveProperty("approval");
      expect(mocks.systemNotify.mock.calls[0][1]).toBe("agents.chat.lifecycle.turn_failed");
    }
  });

  it.each(["limit", "other"])("checks ownsLimit for a terminal_dialog input wait before alerting (%s)", async (result) => {
    let subscription: EpisodeSubscription | undefined;
    mocks.attentionSubscribe.mockImplementation((callback) => {
      subscription = callback;
      return () => undefined;
    });
    mocks.storeState.agents = [{ id: "agent-a", sessionId: "session-a", name: "Claude", projectId: "project-a" }];
    mocks.storeState.sessionAgentRuntimeState = {
      "session-a": { inputReason: "terminal_dialog" },
    };
    mocks.ownsLimit.mockResolvedValueOnce(result === "limit");
    installNotifier();
    const eventId = "hmux:session-a:terminal-a:attention:dialog-1";
    subscription?.({
      episodes: { "agent-a": 1 },
      episodeKinds: { "agent-a": "input" },
      displayStates: { "agent-a": "input" },
      episodeIds: { "agent-a": eventId },
    }, { episodes: {} });
    expect(mocks.ownsLimit).toHaveBeenCalledWith("agent-a", eventId);
    await Promise.resolve();
    await Promise.resolve();
    const alerts = result === "limit" ? 0 : 1;
    expect(mocks.systemNotify).toHaveBeenCalledTimes(alerts);
    expect(mocks.pushAgentNotification).toHaveBeenCalledTimes(alerts);
  });

  it("does not call ownsLimit for a plain input wait without terminal_dialog", async () => {
    let subscription: EpisodeSubscription | undefined;
    mocks.attentionSubscribe.mockImplementation((callback) => {
      subscription = callback;
      return () => undefined;
    });
    mocks.storeState.agents = [{ id: "agent-a", sessionId: "session-a", name: "Claude", projectId: "project-a" }];
    installNotifier();
    const eventId = "hmux:session-a:terminal-a:attention:question-1";
    subscription?.({
      episodes: { "agent-a": 1 },
      episodeKinds: { "agent-a": "input" },
      displayStates: { "agent-a": "input" },
      episodeIds: { "agent-a": eventId },
    }, { episodes: {} });
    await Promise.resolve();
    expect(mocks.ownsLimit).not.toHaveBeenCalled();
    expect(mocks.systemNotify).toHaveBeenCalledTimes(1);
    expect(mocks.pushAgentNotification).toHaveBeenCalledTimes(1);
  });

  it("uses Limit reached (with reset when known) on desktop when Messages from agents is off (#4724)", async () => {
    let subscription: EpisodeSubscription | undefined;
    mocks.attentionSubscribe.mockImplementation((callback) => {
      subscription = callback;
      return () => undefined;
    });
    const prefs = {
      enabled: true,
      approvalRequired: true,
      agentExited: true,
      agentMessage: false,
      suppressWhenVisible: false,
    };
    mocks.storeState.notifyPrefs = prefs;
    mocks.notifyPrefs.mockReturnValue(prefs);
    mocks.storeState.agents = [{ id: "agent-a", sessionId: "session-a", name: "Claude", projectId: "project-a" }];
    mocks.storeState.sessionAgentRuntimeState = {
      "session-a": {
        lifecycle: "running",
        terminalEpoch: "terminal-a",
        attention: "input_required",
        attentionId: "dialog-1",
        inputReason: "terminal_dialog",
      },
    };
    installNotifier();

    // 1. Claude limit dialog without a known reset (displayState "input",
    // confirmed via ownsLimit): desktop alert says "Limit reached", not
    // "The agent needs an answer".
    mocks.ownsLimit.mockResolvedValueOnce(true);
    subscription?.({
      episodes: { "agent-a": 1 },
      episodeKinds: { "agent-a": "input" },
      displayStates: { "agent-a": "input" },
      episodeIds: { "agent-a": "hmux:session-a:terminal-a:attention:dialog-1" },
    }, { episodes: {} });
    await Promise.resolve();
    await Promise.resolve();
    expect(mocks.systemNotify).toHaveBeenCalledTimes(1);
    expect(mocks.systemNotify.mock.calls[0][1]).toBe("agents.status.limitReached");
    expect(mocks.pushAgentNotification).toHaveBeenCalledTimes(1);

    // 2. Limit stop with a known future reset (displayState "limit"):
    // ownsLimit is not asked and desktop alert includes the reset time.
    mocks.ownsLimit.mockClear();
    mocks.systemNotify.mockClear();
    mocks.pushAgentNotification.mockClear();
    const resetsAtMs = Date.now() + 3_600_000;
    subscription?.({
      episodes: { "agent-a": 2 },
      episodeKinds: { "agent-a": "failure" },
      displayStates: { "agent-a": "limit" },
      episodeIds: { "agent-a": "hmux:session-a:terminal-a:attention:dialog-1" },
      recoveryLimits: {
        "agent-a": {
          agentId: "agent-a",
          terminalEpoch: "terminal-a",
          attentionId: "dialog-1",
          resetsAtMs,
        },
      },
    } as Parameters<EpisodeSubscription>[0], { episodes: { "agent-a": 1 } });
    await Promise.resolve();
    expect(mocks.ownsLimit).not.toHaveBeenCalled();
    expect(mocks.systemNotify).toHaveBeenCalledTimes(1);
    expect(mocks.systemNotify.mock.calls[0][1]).toContain("agents.row.limitReached");
    expect(mocks.pushAgentNotification).toHaveBeenCalledTimes(1);
  });

  it("does not ask ownsLimit when the main notification switch is off even with Messages from agents on (#4724)", async () => {
    let subscription: EpisodeSubscription | undefined;
    mocks.attentionSubscribe.mockImplementation((callback) => {
      subscription = callback;
      return () => undefined;
    });
    const prefs = {
      enabled: false,
      approvalRequired: true,
      agentExited: true,
      agentMessage: true,
      suppressWhenVisible: false,
    };
    mocks.storeState.notifyPrefs = prefs;
    mocks.notifyPrefs.mockReturnValue(prefs);
    mocks.storeState.agents = [{ id: "agent-a", sessionId: "session-a", name: "Claude", projectId: "project-a" }];
    mocks.storeState.sessionAgentRuntimeState = {
      "session-a": { inputReason: "terminal_dialog" },
    };
    installNotifier();
    subscription?.({
      episodes: { "agent-a": 1 },
      episodeKinds: { "agent-a": "input" },
      displayStates: { "agent-a": "input" },
      episodeIds: { "agent-a": "hmux:session-a:terminal-a:attention:dialog-1" },
    }, { episodes: {} });
    await Promise.resolve();
    expect(mocks.ownsLimit).not.toHaveBeenCalled();
    expect(mocks.systemNotify).not.toHaveBeenCalled();
    expect(mocks.pushAgentNotification).toHaveBeenCalledTimes(1);
  });

  it("delivers one native dispatch for one stable episode", () => {
    let subscription: EpisodeSubscription | undefined;
    mocks.attentionSubscribe.mockImplementation((callback) => {
      subscription = callback;
      return () => undefined;
    });
    installNotifier();

    const episodes = { "agent-a": 1 };
    const state: EpisodeState = {
      episodes,
      episodeKinds: { "agent-a": "approval" },
      displayStates: { "agent-a": "blocked" },
      episodeIds: { "agent-a": "hmux:session-a:terminal-a:approval:1" },
    };
    subscription?.(state, { episodes: {} });
    // The same episodes again: a refresh, and the outer dispatch of a change
    // during which the watcher recorded the episode, whose `previous` is older.
    for (const previous of [episodes, {}]) {
      subscription?.({ ...state }, { episodes: previous });
    }

    expect(mocks.systemNotify).toHaveBeenCalledTimes(1);
    expect(mocks.systemNotify).toHaveBeenCalledWith(
      "Codex · Workspace",
      "agents.attention.approvalNeeded",
      {
        eventId: "hmux:session-a:terminal-a:approval:1",
        target: {
          kind: "pane",
          desktopId: "desktop-a",
          panelId: "agent:agent-a",
          windowLabel: "main",
          agent: "agent-a",
        },
      },
    );
  });

  it("suppresses delivery when notifications are disabled", () => {
    mocks.notifyPrefs.mockReturnValue({
      enabled: false,
      approvalRequired: true,
      agentExited: true,
      suppressWhenVisible: false,
    });

    notifyAgentEvent("agent-a", "approval", "Approval needed", {
      eventId: "hmux:session-a:terminal-a:approval:2",
    });

    expect(mocks.systemNotify).not.toHaveBeenCalled();
  });

  it("suppresses delivery while the exact pane is visible and focused", () => {
    mocks.notifyPrefs.mockReturnValue({
      enabled: true,
      approvalRequired: true,
      agentExited: true,
      suppressWhenVisible: true,
    });

    notifyAgentEvent("agent-a", "approval", "Approval needed", {
      eventId: "hmux:session-a:terminal-a:approval:3",
    });

    expect(mocks.systemNotify).not.toHaveBeenCalled();
  });

  it.each(["input", "approval"] as const)(
    "still delivers %s for the focused pane of a Space the Work view covers",
    (kind) => {
      mocks.notifyPrefs.mockReturnValue({
        enabled: true,
        approvalRequired: true,
        agentExited: true,
        suppressWhenVisible: true,
      });
      useWindowSidebarStore.getState().setTab("work");
      try {
        notifyAgentEvent("agent-a", kind, "Waiting for you", {
          eventId: `hmux:session-a:terminal-a:${kind}:4`,
        });
      } finally {
        useWindowSidebarStore.getState().setTab("spaces");
      }
      expect(mocks.systemNotify).toHaveBeenCalledOnce();
    },
  );
});

it.each(["input", "approval"] as const)("tells the person of a dispatched worker's %s, which its lead had its time to answer (#4149)", (kind) => {
  // Routed through a const so the extra field doesn't trip the mock
  // fixture's excess-property check.
  const dispatched = {
    id: "agent-a",
    name: "Codex",
    projectId: "project-a",
    workflowDispatch: { schemaVersion: 1, taskId: "task-1", dispatchId: "dispatch-1", generation: 1 },
  };
  mocks.storeState.agents = [dispatched];
  notifyAgentEvent("agent-a", kind, "Body", { eventId: `hmux:session-a:terminal-a:${kind}:6` });
  expect(mocks.systemNotify).toHaveBeenCalledTimes(1);
});

describe("an agent another agent manages", () => {
  // A Chat coordinator, the worker it started, and the worker's own worker:
  // Run parents are the relation owner's facts (agentRelations.ts).
  const lead = { id: "lead", name: "Lead", projectId: "project-a" };
  const worker = { id: "worker", name: "Worker", projectId: "project-a", runParent: { agentId: "lead" } };
  const subWorker = { id: "sub", name: "Sub", projectId: "project-a", runParent: { agentId: "worker" } };

  it("tells the person when only a person can go on, at any depth", async () => {
    mocks.storeState.agents = [lead, worker, subWorker];
    mocks.notifyPrefs.mockReturnValue({
      enabled: true,
      approvalRequired: true,
      agentExited: true,
      agentMessage: true,
      suppressWhenVisible: false,
    });
    for (const kind of ["approval", "failure", "input", "exited", "message"] as const) {
      expect((await notifyAgentEvent("sub", kind, "Body", { eventId: `sub-${kind}` })).desktop)
        .toEqual({ status: "shown" });
    }
    expect(mocks.pushAgentNotification.mock.calls.map(([event]) => event.kind))
      .toEqual(["approval", "failure", "input"]);
  });
});

describe("an agent the person muted", () => {
  const mutedAgent = {
    id: "agent-a",
    name: "Codex",
    projectId: "project-a",
    notificationsMuted: true,
  };

  it("sends no desktop notification and no phone push for any kind", () => {
    mocks.storeState.agents = [mutedAgent];
    for (const kind of ["approval", "failure", "input", "exited", "message"] as const) {
      notifyAgentEvent("agent-a", kind, "Body", { eventId: `event-${kind}` });
      notifyAgentEvent("agent-a", kind, "Body");
    }
    expect(mocks.systemNotify).not.toHaveBeenCalled();
    expect(mocks.pushAgentNotification).not.toHaveBeenCalled();
  });

  it("notifies again once unmuted, and other agents stay audible", () => {
    mocks.storeState.agents = [
      mutedAgent,
      { id: "agent-b", name: "Claude", projectId: "project-a" },
    ];
    notifyAgentEvent("agent-b", "approval", "Approval", { eventId: "event-b" });
    expect(mocks.systemNotify).toHaveBeenCalledTimes(1);
    expect(mocks.pushAgentNotification).toHaveBeenCalledTimes(1);

    mocks.storeState.agents = [{ id: "agent-a", name: "Codex", projectId: "project-a" }];
    notifyAgentEvent("agent-a", "approval", "Approval", { eventId: "event-a" });
    expect(mocks.systemNotify).toHaveBeenCalledTimes(2);
    expect(mocks.pushAgentNotification).toHaveBeenCalledTimes(2);
  });
});

describe("a request the person answers in Work (#3113, #4173)", () => {
  const pane = { kind: "pane", desktopId: "desktop-a", panelId: "agent:agent-a", windowLabel: "main" };

  it("names the agent beside its pane, or alone without one", async () => {
    await notifyAgentEvent("agent-a", "approval", "Approval", { eventId: "event-1" });
    expect(mocks.systemNotify).toHaveBeenLastCalledWith("Codex · Workspace", "Approval", {
      eventId: "event-1",
      target: { ...pane, agent: "agent-a" },
    });
    mocks.mountedDockviewEntries.mockReturnValue([]);
    mocks.getDockview.mockReturnValue(undefined);
    await notifyAgentEvent("agent-a", "input", "Question", { eventId: "event-2" });
    expect(mocks.systemNotify).toHaveBeenLastCalledWith("Codex · Workspace", "Question", {
      eventId: "event-2",
      target: { kind: "work", agent: "agent-a", windowLabel: "main" },
    });
  });

  it("names the agent of a sign-in too, and keeps the pane of an exit", async () => {
    await notifyAgentEvent("agent-a", "signIn", "Signed out", { eventId: "event-6" });
    expect(mocks.systemNotify).toHaveBeenLastCalledWith("Codex · Workspace", "Signed out", {
      eventId: "event-6",
      target: { ...pane, agent: "agent-a" },
    });
    await notifyAgentEvent("agent-a", "exited", "Session ended", { eventId: "event-7" });
    expect(mocks.systemNotify).toHaveBeenLastCalledWith("Codex · Workspace", "Session ended", {
      eventId: "event-7",
      target: pane,
    });
  });
});

describe("agent messages (dure notify)", () => {
  it("shows the message beside the agent's visible pane, with its pane target and no phone push", async () => {
    mocks.notifyPrefs.mockReturnValue({ enabled: true, agentMessage: true, suppressWhenVisible: true });
    const receipt = await notifyAgentEvent("agent-a", "message", "Build is green", { eventId: "notify:n.1" });
    expect(mocks.systemNotify).toHaveBeenCalledWith("Codex · Workspace", "Build is green", {
      eventId: "notify:n.1",
      target: { kind: "pane", desktopId: "desktop-a", panelId: "agent:agent-a", windowLabel: "main" },
    });
    expect(mocks.pushAgentNotification).not.toHaveBeenCalled();
    expect(receipt).toEqual({
      agent: { id: "agent-a", name: "Codex", project: "Workspace" },
      desktop: { status: "shown" },
      phone: { status: "not_sent", reason: "unsupported" },
    });
  });

  it("holds back an answer in the agent's pane while the person looks at it (#3242)", async () => {
    const answer = { eventId: "notify:t.1", inPane: true };
    mocks.notifyPrefs.mockReturnValue({ enabled: true, agentMessage: true, suppressWhenVisible: true });
    expect((await notifyAgentEvent("agent-a", "message", "Fixed", answer)).desktop)
      .toEqual({ status: "not_sent", reason: "visible" });
    expect(mocks.systemNotify).not.toHaveBeenCalled();
    // The person asked for alerts of visible panes too.
    mocks.notifyPrefs.mockReturnValue({ enabled: true, agentMessage: true, suppressWhenVisible: false });
    await notifyAgentEvent("agent-a", "message", "Fixed", answer);
    expect(mocks.systemNotify).toHaveBeenLastCalledWith("Codex · Workspace", "Fixed", {
      eventId: "notify:t.1",
      target: { kind: "pane", desktopId: "desktop-a", panelId: "agent:agent-a", windowLabel: "main" },
    });
    // Messages from agents are off.
    mocks.notifyPrefs.mockReturnValue({ enabled: true, agentMessage: false, suppressWhenVisible: false });
    expect((await notifyAgentEvent("agent-a", "message", "Fixed", answer)).desktop).toEqual({ status: "disabled" });
    expect(mocks.systemNotify).toHaveBeenCalledOnce();
  });

  it("names the Work conversation a message is kept in beside its pane, or alone without one (#3105)", async () => {
    mocks.notifyPrefs.mockReturnValue({ enabled: true, agentMessage: true, suppressWhenVisible: true });
    const kept = { organization: "org-1", conversation: "cnv-agent" };
    await notifyAgentEvent("agent-a", "message", "Build is green", { eventId: "notify:w.1", kept });
    expect(mocks.systemNotify).toHaveBeenLastCalledWith("Codex · Workspace", "Build is green", {
      eventId: "notify:w.1",
      target: {
        kind: "pane",
        desktopId: "desktop-a",
        panelId: "agent:agent-a",
        windowLabel: "main",
        work: kept,
      },
    });
    // An agent with no pane: the conversation alone.
    mocks.mountedDockviewEntries.mockReturnValue([]);
    mocks.getDockview.mockReturnValue(undefined);
    await notifyAgentEvent("agent-a", "message", "Build is green", { eventId: "notify:w.2", kept });
    expect(mocks.systemNotify).toHaveBeenLastCalledWith("Codex · Workspace", "Build is green", {
      eventId: "notify:w.2",
      target: { kind: "work", ...kept, windowLabel: "main" },
    });
    // An alert that is no message keeps its pane's route alone. A finished
    // turn was that alert, and raises none since #3124.
    mocks.notifyPrefs.mockReturnValue({ enabled: true, agentExited: true, suppressWhenVisible: false });
    mocks.mountedDockviewEntries.mockReturnValue([["desktop-a", mountedPane("agent:agent-a")]]);
    await notifyAgentEvent("agent-a", "exited", "Session ended", { eventId: "exit:w.3" });
    expect(mocks.systemNotify).toHaveBeenLastCalledWith("Codex · Workspace", "Session ended", {
      eventId: "exit:w.3",
      target: { kind: "pane", desktopId: "desktop-a", panelId: "agent:agent-a", windowLabel: "main" },
    });
  });

  it("holds back a kept message while a window shows the newest of its conversation", async () => {
    const kept = { organization: "org-1", conversation: `cnv-${"a".repeat(32)}` };
    const elsewhere = { organization: "org-1", conversation: `cnv-${"b".repeat(32)}` };
    windowChatViews.said("main", [{ ...kept, latest: true }]);
    try {
      mocks.notifyPrefs.mockReturnValue({ enabled: true, agentMessage: true, suppressWhenVisible: true });
      expect(await notifyAgentEvent("agent-a", "message", "Done", { eventId: "notify:k.1", kept })).toEqual({
        agent: { id: "agent-a", name: "Codex", project: "Workspace" },
        desktop: { status: "not_sent", reason: "visible" },
        phone: { status: "not_sent", reason: "unsupported" },
      });
      expect(mocks.systemNotify).not.toHaveBeenCalled();
      // Another conversation, or one not kept, is shown.
      expect((await notifyAgentEvent("agent-a", "message", "Done", { eventId: "notify:k.2", kept: elsewhere })).desktop)
        .toEqual({ status: "shown" });
      expect((await notifyAgentEvent("agent-a", "message", "Done", { eventId: "notify:k.3" })).desktop)
        .toEqual({ status: "shown" });
      // Scrolled up from its newest message, the person has not seen it.
      windowChatViews.said("main", [{ ...kept, latest: false }]);
      expect((await notifyAgentEvent("agent-a", "message", "Done", { eventId: "notify:k.4", kept })).desktop)
        .toEqual({ status: "shown" });
      // With "Suppress while focused" off it is shown in view too.
      windowChatViews.said("main", [{ ...kept, latest: true }]);
      mocks.notifyPrefs.mockReturnValue({ enabled: true, agentMessage: true, suppressWhenVisible: false });
      expect((await notifyAgentEvent("agent-a", "message", "Done", { eventId: "notify:k.5", kept })).desktop)
        .toEqual({ status: "shown" });
      // The person's mute is named before what is in view.
      mocks.storeState.agents = [{ id: "agent-a", name: "Codex", projectId: "project-a", notificationsMuted: true }];
      mocks.notifyPrefs.mockReturnValue({ enabled: true, agentMessage: true, suppressWhenVisible: true });
      expect((await notifyAgentEvent("agent-a", "message", "Done", { eventId: "notify:k.6", kept })).desktop)
        .toEqual({ status: "not_sent", reason: "muted" });
      expect(mocks.systemNotify).toHaveBeenCalledTimes(4);
    } finally {
      windowChatViews.said("main", []);
    }
  });

  it("lets a dispatched worker's explicit message through", async () => {
    mocks.storeState.agents = [{
      id: "agent-a",
      name: "Codex",
      projectId: "project-a",
      workflowDispatch: { schemaVersion: 1, taskId: "task-1", dispatchId: "dispatch-1", generation: 1 },
    }];
    mocks.notifyPrefs.mockReturnValue({ enabled: true, agentMessage: true });
    expect((await notifyAgentEvent("agent-a", "message", "Done", { eventId: "notify:n.2" })).desktop)
      .toEqual({ status: "shown" });
  });

  it("tells the sender that the person muted this agent", async () => {
    mocks.storeState.agents = [{ id: "agent-a", name: "Codex", projectId: "project-a", notificationsMuted: true }];
    mocks.notifyPrefs.mockReturnValue({ enabled: true, agentMessage: true });
    expect(await notifyAgentEvent("agent-a", "message", "Hi", { eventId: "notify:n.6" })).toEqual({
      agent: { id: "agent-a", name: "Codex", project: "Workspace" },
      desktop: { status: "not_sent", reason: "muted" },
      phone: { status: "not_sent", reason: "muted" },
    });
    expect(mocks.systemNotify).not.toHaveBeenCalled();
  });

  it("opens Work for the group named by the title", async () => {
    mocks.notifyPrefs.mockReturnValue({ enabled: true, agentMessage: true });
    await notifyAgentEvent(null, "message", "Work is at its weekly limit.", {
      eventId: "notify:group", workTitle: "2 agents stopped",
    });
    expect(mocks.systemNotify).toHaveBeenCalledWith(
      "2 agents stopped", "Work is at its weekly limit.",
      { eventId: "notify:group", target: { kind: "work", windowLabel: "main" } },
    );
  });

  it("titles a message from outside any agent without naming an agent or a pane", async () => {
    mocks.notifyPrefs.mockReturnValue({ enabled: true, agentMessage: true, suppressWhenVisible: true });
    const receipt = await notifyAgentEvent(null, "message", "Backup finished", { eventId: "notify:n.3" });
    expect(mocks.systemNotify).toHaveBeenCalledWith(
      "notifications.agentMessage.personTitle",
      "Backup finished",
      { eventId: "notify:n.3", target: undefined },
    );
    expect(receipt).toEqual({
      agent: null,
      desktop: { status: "shown" },
      phone: { status: "not_sent", reason: "no_agent" },
    });
  });

  it("titles a command's message from a server by the server, and only a command's", async () => {
    mocks.notifyPrefs.mockReturnValue({ enabled: true, agentMessage: true, suppressWhenVisible: true });
    await notifyAgentEvent(null, "message", "Build done", {
      eventId: "notify:n.4",
      server: "build box",
    });
    expect(mocks.systemNotify).toHaveBeenLastCalledWith(
      'notifications.agentMessage.serverCommandTitle {"server":"build box"}',
      "Build done",
      { eventId: "notify:n.4", target: undefined },
    );
  });

  it.each([
    { enabled: false, agentMessage: true },
    { enabled: true, agentMessage: false },
  ])("reports a disabled desktop for %o", async (prefs) => {
    mocks.notifyPrefs.mockReturnValue(prefs);
    const receipt = await notifyAgentEvent("agent-a", "message", "Hi", { eventId: "notify:n.4" });
    expect(mocks.systemNotify).not.toHaveBeenCalled();
    expect(receipt.desktop).toEqual({ status: "disabled" });
  });

  it.each([
    [{ accepted: false, reason: "permission-denied" }, { status: "permission_denied", reason: "permission-denied" }],
    [{ accepted: false, reason: "permission-not-requested" }, { status: "permission_denied", reason: "permission-not-requested" }],
    [{ accepted: false, reason: "dispatch-failed" }, { status: "failed", reason: "dispatch-failed" }],
    [{ accepted: false, reason: "backend-error" }, { status: "failed", reason: "backend-error" }],
  ])("reports the native adapter's refusal %o", async (native, desktop) => {
    mocks.notifyPrefs.mockReturnValue({ enabled: true, agentMessage: true });
    mocks.systemNotify.mockResolvedValue(native);
    expect((await notifyAgentEvent("agent-a", "message", "Hi", { eventId: "notify:n.5" })).desktop)
      .toEqual(desktop);
  });

  it("reports what the existing kinds did through the same table", async () => {
    mocks.notifyPrefs.mockReturnValue({ enabled: true, approvalRequired: true, agentExited: true, suppressWhenVisible: false });
    expect(await notifyAgentEvent("agent-a", "approval", "Approval", { eventId: "event-a" })).toMatchObject({
      desktop: { status: "shown" },
      phone: { status: "queued" },
    });
    expect((await notifyAgentEvent("agent-a", "exited", "Exited")).phone)
      .toEqual({ status: "not_sent", reason: "unsupported" });
    expect((await notifyAgentEvent("missing", "approval", "Approval", { eventId: "event-b" })).desktop)
      .toEqual({ status: "not_sent", reason: "no_agent" });
  });

  it("skips suppressed kept notices without starting a background direct watch and skips already-read answers (#5689)", async () => {
    const stop = installAgentAttentionNotifier();
    try {
      mocks.storeState.agents = [{ id: "agent-a", name: "Codex", projectId: "project-a", notificationsMuted: true }];
      mocks.notifyPrefs.mockReturnValue({ enabled: true, agentMessage: true });
      await notifyAgentEvent("agent-a", "message", "Kept", {
        eventId: "notify:cnv-1:1",
        track: {
          kind: "kept",
          eventId: "notify:cnv-1:1",
          profiles: new Set(["local"]),
          organization: "org-1",
          conversation: "cnv-1",
          seq: 1,
        },
      });
      expect(mocks.watchDirectConversations).not.toHaveBeenCalled();

      mocks.storeState.agents = [{ id: "agent-a", name: "Codex", projectId: "project-a" }];
      mocks.attentionState = {
        episodes: {},
        readMarks: { "agent-a": { "epoch-1": 2 } },
      };
      const receipt = await notifyAgentEvent("agent-a", "message", "Answer", {
        eventId: "notify:t.1",
        inPane: true,
        track: {
          kind: "answer",
          eventId: "notify:t.1",
          agentId: "agent-a",
          terminalEpoch: "epoch-1",
          turns: 2,
        },
      });
      expect(receipt.desktop).toEqual({ status: "not_sent", reason: "visible" });
      expect(mocks.systemNotify).not.toHaveBeenCalled();
    } finally {
      stop();
    }
  });

  it("skips notifyAgentExited when the agent restarts while stoppedByItsBackend awaits (#5689)", async () => {
    mocks.storeState.agents = [{ id: "agent-a", sessionId: "session-a", name: "Codex", projectId: "project-a" }];
    mocks.storeState.sessionAgentRuntimeState = { "session-a": { terminalEpoch: "epoch-1" } };
    mocks.attentionState = { displayStates: { "agent-a": "exited" } };
    mocks.inspect.mockImplementation(async () => {
      // Agent restarts before backend inspect returns.
      mocks.storeState.sessionAgentRuntimeState = { "session-a": { terminalEpoch: "epoch-2" } };
      mocks.attentionState = { displayStates: { "agent-a": "working" } };
      return { state: "running" };
    });
    mocks.notifyPrefs.mockReturnValue({ enabled: true, agentExited: true, suppressWhenVisible: false });

    await notifyAgentExited("agent-a");
    expect(mocks.systemNotify).not.toHaveBeenCalled();
  });

  it("skips announceEpisode when an approval or failure settles while ownsLimit awaits (#5689)", async () => {
    let subscription:
      | ((state: Record<string, unknown>, prev: Record<string, unknown>) => void)
      | undefined;
    mocks.attentionSubscribe.mockImplementation((callback) => {
      subscription = callback;
      return () => undefined;
    });
    mocks.storeState.agents = [{ id: "agent-a", sessionId: "session-a", name: "Codex", projectId: "project-a" }];
    mocks.storeState.notifyPrefs = { enabled: true, agentMessage: true };
    mocks.notifyPrefs.mockReturnValue({ enabled: true, approvalRequired: true, agentExited: true, suppressWhenVisible: false });
    mocks.attentionState = { episodes: {}, displayStates: { "agent-a": "error" } };
    mocks.ownsLimit.mockImplementation(async () => {
      // Failure resolved while ownsLimit IPC was in flight.
      mocks.attentionState = { episodes: { "agent-a": 1 }, displayStates: { "agent-a": "working" } };
      return false;
    });

    const stop = installAgentAttentionNotifier();
    try {
      subscription?.({
        episodes: { "agent-a": 1 },
        episodeKinds: { "agent-a": "failure" },
        displayStates: { "agent-a": "error" },
        episodeIds: { "agent-a": "hmux:session-a:epoch-1:attention:err-1" },
      }, { episodes: {} });
      await Promise.resolve();
      await Promise.resolve();
      expect(mocks.ownsLimit).toHaveBeenCalledTimes(1);
      expect(mocks.systemNotify).not.toHaveBeenCalled();
    } finally {
      stop();
    }
  });

  it("keeps Claude terminal_dialog limit alert across input->limit flips during ownsLimit and resting exit (#5689)", async () => {
    const subscribers: Array<(state: Record<string, unknown>, prev: Record<string, unknown>) => void> = [];
    mocks.attentionSubscribe.mockImplementation((callback) => {
      subscribers.push(callback);
      return () => undefined;
    });
    const notifySubscribers = (next: Record<string, unknown>) => {
      const prev = mocks.attentionState;
      mocks.attentionState = next;
      for (const listener of subscribers) listener(next, prev);
    };
    mocks.storeState.agents = [{ id: "agent-a", sessionId: "session-a", name: "Claude", projectId: "project-a" }];
    mocks.storeState.sessionAgentRuntimeState = {
      "session-a": {
        lifecycle: "running",
        terminalEpoch: "epoch-1",
        attention: "input_required",
        attentionId: "dialog-1",
        inputReason: "terminal_dialog",
      },
    };
    const prefs = {
      enabled: true,
      approvalRequired: true,
      agentExited: true,
      agentMessage: false,
      suppressWhenVisible: false,
    };
    mocks.storeState.notifyPrefs = prefs;
    mocks.notifyPrefs.mockReturnValue(prefs);
    mocks.attentionState = { episodes: {}, displayStates: { "agent-a": "input" } };
    mocks.ownsLimit.mockImplementation(async () => {
      // recoveryLimits arrives while ownsLimit awaits, flipping "input" -> "limit".
      mocks.attentionState = { episodes: { "agent-a": 1 }, displayStates: { "agent-a": "limit" } };
      return true;
    });

    const stop = installAgentAttentionNotifier();
    try {
      const eventId = "hmux:session-a:epoch-1:attention:dialog-1";
      notifySubscribers({
        episodes: { "agent-a": 1 },
        episodeKinds: { "agent-a": "input" },
        displayStates: { "agent-a": "input" },
        episodeIds: { "agent-a": eventId },
      });
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
      expect(mocks.systemNotify).toHaveBeenCalledTimes(1);
      expect(mocks.systemNotify.mock.calls[0][1]).toBe("agents.status.limitReached");

      // Cached reset expires ("limit" -> "input") and agent rests ("exited"): alert stays.
      notifySubscribers({ episodes: { "agent-a": 1 }, displayStates: { "agent-a": "input" } });
      notifySubscribers({ episodes: { "agent-a": 1 }, displayStates: { "agent-a": "exited" } });
      expect(mocks.systemWithdraw).not.toHaveBeenCalled();

      // Resuming withdraws the limit alert.
      notifySubscribers({ episodes: { "agent-a": 1 }, displayStates: { "agent-a": "working" } });
      expect(mocks.systemWithdraw).toHaveBeenCalledWith([eventId]);
    } finally {
      stop();
    }
  });
});

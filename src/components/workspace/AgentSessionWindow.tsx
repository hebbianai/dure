import { AgentNameEdit } from "@/components/agents/AgentNameEdit";
import { NativeAgentResponseView } from "@/components/agents/NativeAgentResponseView";
import { AgentToolbarSurfaceProvider } from "@/components/agents/useAgentToolbarControls";
import { useAgentTitle } from "@/components/agents/useAgentTitle";
import { useAgentChatSession } from "@/components/agents/chat/useAgentChatSession";
import { StructuredAgentView } from "@/components/panels/StructuredAgentView";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  type ComponentProps,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { flushSync } from "react-dom";
import { PanelStatus } from "@/components/common/PanelStatus";
import { ContinuedConversationNote } from "@/components/sessions/ContinuedConversationNote";
import { useFollowNewConversation } from "@/components/sessions/useFollowConversation";
import { SessionRegion } from "@/components/terminal/SessionRegion";
import { StructuredTerminalRecoveryStatus } from "@/components/terminal/structured/StructuredTerminalRecoveryStatus";
import { TerminalView } from "@/components/terminal/TerminalView";
import { NativeAgentToolbar } from "@/components/panels/NativeAgentToolbar";
import { useAgentSessionWindowRehost } from "@/components/workspace/useAgentSessionWindowRehost";
import {
  useAgentSessionWindowChatRuntime,
  useAgentSessionWindowToolbarRuntime,
} from "@/components/workspace/useAgentSessionWindowToolbarRuntime";
import {
  isAgentOpenElsewhere,
  useAgentSessionWindowRecovery,
  useShownAgentId,
} from "@/components/workspace/useAgentSessionWindowConversation";
import {
  SecondaryWindowShell,
  useSecondaryWindowBoot,
  windowChromeDragHandler,
} from "@/components/workspace/SecondaryWindowShell";
import { WindowKeepOnTopToggle } from "@/components/workspace/WindowKeepOnTopToggle";
import type { AgentStructuredInteractionProfileV1 } from "@/lib/agents/chat/agentInteractionProfile";
import { t } from "@/lib/i18n";
import { preloadTerminalFont } from "@/lib/terminal/renderer/terminalFontPreload";
import {
  beginTerminalDocumentResize,
  finishTerminalDocumentResize,
} from "@/lib/terminal/geometry/terminalDocumentResizeTransaction";
import { bindTerminalNativeWindowResize } from "@/lib/terminal/geometry/terminalNativeWindowResize";
import type { TerminalWindowFocusProbe } from "@/lib/terminal/terminalWindowFocusProbe";
import {
  isHmuxPaneBinding,
  type TerminalPaneBindingV1,
} from "@/lib/terminal/terminalBinding";
import { useNativeWindowTheme } from "@/lib/platform/windowAppearance";
import { useResolvedDark } from "@/lib/theme/themePreference";
import { toggleWindowMaximizeAtomic } from "@/lib/ipc/system";
import {
  agentSessionWindowTarget,
  agentSessionWindowTargetKey,
} from "@/lib/workspace/window/agentSessionWindowTarget";
import { useTerminalFontShortcut } from "@/lib/workspace/window/windowShortcutHooks";
import {
  restoreWindowAfterSecondaryClose,
  useNativeShellGlass,
  useNativeTrafficLightDrop,
} from "@/lib/workspace/window/windows";
import {
  revealSecondaryWindow,
  SECONDARY_WINDOW_CLOSE_TIMEOUT_MS,
  withSecondaryWindowTimeout,
} from "@/lib/workspace/window/secondaryWindowOperation";
import {
  type AgentSessionSource,
  currentAgentSessionSource,
  normalizeAgentSessionSourcePaneOwnerId,
  normalizeAgentSessionSourceWindowLabel,
  publishAgentSessionRuntimeState,
  setAgentSessionSourceOpen,
  subscribeAgentSessionSource,
} from "@/lib/workspace/window/agentSessionWindowSource";
import { beginLargeViewReturnToWindow } from "@/lib/workspace/window/largeViewReturnHandoff";
import { LargeViewSurfaceRetirementDrain } from "@/lib/workspace/window/largeViewReturnTransaction";
import {
  shellChromeClass,
  shellEdgeOverlayClass,
  useWindowShellShape,
} from "@/lib/workspace/window/windowShellShape";
import { useDurableWindowClose } from "@/lib/workspace/window/useDurableWindowClose";
import { cn } from "@/lib/utils";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/**
 * ?sessionWindow=<agentId>로 열린 Agent의 단독 큰 창. Agent의 pane과 같은 view를
 * 그린다: Terminal Agent는 Hmux 세션, Chat Agent는 그 대화.
 *
 * Dockview pane을 옮기거나 복제하지 않는다. 이 창이 살아 있는 동안 원본 pane은
 * runtime을 계속 소유하고, 표면만 내려놓은 채 이 창을 앞으로 가져오는 proxy로
 * 남는다.
 */
export function AgentSessionWindowRoot({
  agentId: openedFor,
  sourceWindowLabel = "main",
  sourcePaneOwnerId,
  windowFocusProbe,
  agentOverride,
}: {
  agentId: string;
  sourceWindowLabel?: string;
  sourcePaneOwnerId?: string;
  /** Development-only native lifecycle probe used by the real-window QA. */
  windowFocusProbe?: TerminalWindowFocusProbe;
  /** Development-only durable-store-independent agent used by native QA. */
  agentOverride?: Agent;
}) {
  useNativeWindowTheme();
  const fullscreen = useWindowShellShape();
  useNativeShellGlass(fullscreen, useResolvedDark());
  useNativeTrafficLightDrop(fullscreen);
  const [toolbarSource, setToolbarSource] = useState<AgentSessionSource>(() => ({
    windowLabel: normalizeAgentSessionSourceWindowLabel(sourceWindowLabel),
    paneOwnerId: normalizeAgentSessionSourcePaneOwnerId(sourcePaneOwnerId),
  }));
  const sourceRef = useRef(toolbarSource);
  const moveToSource = useCallback((source: AgentSessionSource) => {
    sourceRef.current = source;
    setToolbarSource(source);
  }, []);
  const [agentId, showAgentId] = useShownAgentId(openedFor, moveToSource);
  const storedAgent = useStore((state) =>
    state.agents.find((candidate) => candidate.id === agentId),
  );
  const agent = agentOverride ?? storedAgent;
  // The pane header's title authority, for the heading and the native title.
  const title = useAgentTitle(agent);
  // Shared secondary-window boot (dark class, language, keyboard focus,
  // store sync) — the native title follows the agent's title too.
  const lang = useSecondaryWindowBoot(title ? `Dure — ${title}` : "Dure");
  const target = agent ? agentSessionWindowTarget(agent) : undefined;
  const targetKey = agentSessionWindowTargetKey(target);
  const binding = target?.kind === "terminal" ? target.binding : undefined;
  const largeViewAvailable = Boolean(target);
  const structuredBinding =
    isHmuxPaneBinding(binding) && binding.source === "local"
      ? binding
      : undefined;
  const returnIdentity = isHmuxPaneBinding(binding)
    ? { workspaceId: binding.workspaceId, sessionId: binding.sessionId }
    : undefined;
  const [closing, setClosing] = useState(false);
  // The source pane hands its presentation over only once this window shows
  // the same runtime generation: the terminal's first geometry, or the Chat's
  // first page.
  const [readyKey, setReadyKey] = useState<string>();
  const largeViewReady = targetKey !== undefined && targetKey === readyKey;
  const initialGeometryGenerationRef = useRef<number | undefined>(undefined);
  const structuredSurfaceRetirementsRef = useRef(
    new LargeViewSurfaceRetirementDrain(),
  );
  const closeReturnSourceRef = useRef<AgentSessionSource | undefined>(undefined);
  const disposedRef = useRef(false);

  useLayoutEffect(() => {
    if (!structuredBinding) return;
    const generation = beginTerminalDocumentResize(
      document,
      structuredBinding.sessionId,
    );
    initialGeometryGenerationRef.current = generation;
    return () => {
      if (initialGeometryGenerationRef.current !== generation) return;
      initialGeometryGenerationRef.current = undefined;
      finishTerminalDocumentResize(document, "surface_ready", generation);
    };
  }, [structuredBinding?.sessionId]);

  useEffect(() => {
    if (!structuredBinding) return;
    return bindTerminalNativeWindowResize(
      document,
      structuredBinding.sessionId,
    );
  }, [structuredBinding?.sessionId]);

  const onGeometryObserved = useCallback(() => {
    if (targetKey) setReadyKey(targetKey);
    const generation = initialGeometryGenerationRef.current;
    if (generation === undefined) return;
    initialGeometryGenerationRef.current = undefined;
    finishTerminalDocumentResize(document, "surface_ready", generation);
  }, [targetKey]);
  const onChatReady = useCallback(() => {
    if (targetKey) setReadyKey(targetKey);
  }, [targetKey]);
  const onStructuredSurfaceRetirement = useCallback(
    (retirement: Promise<void>) => {
      structuredSurfaceRetirementsRef.current.report(retirement);
    },
    [],
  );
  useEffect(() => {
    preloadTerminalFont(useStore.getState().uiPrefs?.terminalFontFamily ?? "");
  }, []);
  useEffect(() => {
    disposedRef.current = false;
    return () => {
      disposedRef.current = true;
    };
  }, []);
  useTerminalFontShortcut();

  useEffect(() => {
    const source = {
      windowLabel: normalizeAgentSessionSourceWindowLabel(sourceWindowLabel),
      paneOwnerId: normalizeAgentSessionSourcePaneOwnerId(sourcePaneOwnerId),
    };
    moveToSource(source);
  }, [moveToSource, sourcePaneOwnerId, sourceWindowLabel]);

  useEffect(() => {
    if (!largeViewAvailable) return;
    setAgentSessionSourceOpen(agentId, toolbarSource, largeViewReady);
    return () => setAgentSessionSourceOpen(agentId, toolbarSource, false);
  }, [agentId, largeViewAvailable, largeViewReady, toolbarSource]);

  useEffect(
    () =>
      subscribeAgentSessionSource(agentId, (source) => {
        setAgentSessionSourceOpen(agentId, sourceRef.current, false);
        moveToSource(source);
      }),
    [agentId, moveToSource],
  );

  useEffect(() => {
    if (!binding) return;
    const publish = () => {
      const runtimeState =
        useStore.getState().sessionAgentRuntimeState[binding.sessionId];
      if (!runtimeState) return;
      void publishAgentSessionRuntimeState(
        toolbarSource.windowLabel,
        binding.sessionId,
        runtimeState,
      ).catch(() => {});
    };
    publish();
    return useStore.subscribe((state, previous) => {
      if (
        state.sessionAgentRuntimeState[binding.sessionId] ===
        previous.sessionAgentRuntimeState[binding.sessionId]
      ) {
        return;
      }
      publish();
    });
  }, [binding?.sessionId, toolbarSource.windowLabel]);

  // One close transaction for both views. Only a terminal has a Host
  // geometry proposal to hand back; a Chat close just returns the source pane
  // its presentation.
  useDurableWindowClose({
    enabled: largeViewAvailable,
    prepare: async () => {
      if (!largeViewAvailable) return;
      const win = getCurrentWindow();
      const returnSource = currentAgentSessionSource(
        agentId,
        sourceRef.current,
      );
      closeReturnSourceRef.current = returnSource;
      try {
        await withSecondaryWindowTimeout(
          "large view native conceal",
          win.hide(),
          SECONDARY_WINDOW_CLOSE_TIMEOUT_MS,
        );
      } catch (error) {
        console.warn("[large-view] failed to conceal before close", error);
      }
      setAgentSessionSourceOpen(agentId, returnSource, false);
      // The source must cover its retained large grid before its workspace
      // window becomes visible. This acknowledgement is bounded and fails open
      // if that exact originating window is no longer available.
      const preparedReturn = returnIdentity
        ? await beginLargeViewReturnToWindow(
            {
              ...returnIdentity,
              ...(returnSource.paneOwnerId
                ? { sourcePaneOwnerId: returnSource.paneOwnerId }
                : {}),
            },
            win.label,
            returnSource.windowLabel,
          )
        : undefined;
      // The native close request is outside React's event system. Commit the
      // TerminalView unmount before waiting for its exact structured
      // attachment to retire from the Host geometry proposal set.
      flushSync(() => setClosing(true));
      let largeSurfaceRetired = true;
      try {
        await withSecondaryWindowTimeout(
          "large view structured surface retirement",
          structuredSurfaceRetirementsRef.current.wait(),
          SECONDARY_WINDOW_CLOSE_TIMEOUT_MS,
        );
      } catch (error) {
        largeSurfaceRetired = false;
        console.warn(
          "[hmux] failed to retire the large structured surface",
          error,
        );
      }
      if (preparedReturn && largeSurfaceRetired) {
        await withSecondaryWindowTimeout(
          "large view surface retirement signal",
          preparedReturn.markLargeSurfaceRetired(),
          SECONDARY_WINDOW_CLOSE_TIMEOUT_MS,
        ).catch((error) => {
          console.warn(
            "[hmux] failed to confirm the large-view surface retirement",
            error,
          );
        });
      }
      // Retire the large surface before focusing the originating window so the
      // Host resolves geometry from the source pane's proposal alone.
      await restoreWindowAfterSecondaryClose(returnSource.windowLabel).catch(
        () => {},
      );
    },
    close: () =>
      withSecondaryWindowTimeout(
        "large view native close",
        getCurrentWindow().close(),
        SECONDARY_WINDOW_CLOSE_TIMEOUT_MS,
      ),
    onFailure: async (error) => {
      const returnSource = closeReturnSourceRef.current;
      if (returnSource) {
        setAgentSessionSourceOpen(agentId, returnSource, true);
        if (!disposedRef.current) {
          flushSync(() => setClosing(false));
          await revealSecondaryWindow(getCurrentWindow()).catch((revealError) => {
            console.warn(
              "[large-view] failed to reveal after close failure",
              revealError,
            );
          });
        }
      }
      console.error("[large-view] failed to close window", error);
    },
  });

  // Double-click maximize wraps the native toggle in a terminal document
  // resize transaction — this stays here, never inside the shared shell.
  const onHeaderMouseDown = windowChromeDragHandler(() => {
    if (!binding) {
      getCurrentWindow().toggleMaximize().catch(() => {});
      return;
    }
    const generation = beginTerminalDocumentResize(document, binding.sessionId);
    void toggleWindowMaximizeAtomic()
      .catch(() => {})
      .finally(() => {
        finishTerminalDocumentResize(document, "native_window", generation);
      });
  });
  const shellEdgeOverlay = shellEdgeOverlayClass(fullscreen);

  return (
    <SecondaryWindowShell
      key={lang}
      className={cn("relative overflow-hidden", shellChromeClass(fullscreen))}
    >
      <header
        data-tauri-drag-region
        className="z-10 flex h-[var(--app-chrome-bar-height)] shrink-0 items-center border-b border-border/60 bg-sidebar pr-3 pl-[82px] text-sidebar-foreground select-none"
        onMouseDown={onHeaderMouseDown}
      >
        <AgentSessionWindowHeading agentId={agent?.id} title={title} />
        <WindowKeepOnTopToggle className="ml-2" />
      </header>
      {agent && target?.kind === "chat" && !closing ? (
        <AgentSessionWindowChat
          key={targetKey}
          agent={agent}
          profile={target.profile}
          source={toolbarSource}
          onReady={onChatReady}
        />
      ) : agent && binding && !closing ? (
        <AgentSessionWindowTerminal
          key={agent.id}
          agent={agent}
          binding={binding}
          source={toolbarSource}
          onFollow={showAgentId}
          windowFocusProbe={windowFocusProbe}
          onGeometryObserved={onGeometryObserved}
          onStructuredSurfaceRetirement={onStructuredSurfaceRetirement}
        />
      ) : (
        <div className="relative min-h-0 flex-1">
          <PanelStatus>
            {agent
              ? t("workspace.agentWindow.unavailable")
              : t("common.agentDeleted")}
          </PanelStatus>
        </div>
      )}
      {/* 창 경계 — 자식이 가장자리까지 채워 루트 inset 그림자를 덮으므로
          경계선은 맨 위 오버레이가 그린다(windowShellShape 주석). */}
      {shellEdgeOverlay && <div aria-hidden className={shellEdgeOverlay} />}
    </SecondaryWindowShell>
  );
}

/** The window's heading: the Agent's title, which renames it in place
 * (AgentNameEdit) as the Work card's does, or that the Agent is gone. */
function AgentSessionWindowHeading({
  agentId,
  title,
}: {
  agentId: string | undefined;
  title: string | undefined;
}) {
  const [renaming, setRenaming] = useState(false);
  return (
    <span className="min-w-0 flex-1 text-xs leading-5 font-medium">
      {agentId && title !== undefined ? (
        <AgentNameEdit
          agentId={agentId}
          title={title}
          editing={renaming}
          onEditingChange={setRenaming}
        />
      ) : (
        <span className="block truncate">{t("common.agentDeleted")}</span>
      )}
    </span>
  );
}

/** The Agent's one toolbar and its response view, both driven by the source
 * pane's runtime through the same View port. When its session ended, the
 * window says so and what goes on as the pane does, or follows the
 * conversation to the Agent it went on in. */
function AgentSessionWindowTerminal({
  agent,
  binding,
  source,
  onFollow,
  ...terminal
}: {
  agent: Agent;
  binding: TerminalPaneBindingV1;
  source: AgentSessionSource;
  onFollow(agentId: string): void;
} & Pick<
  ComponentProps<typeof TerminalView>,
  "windowFocusProbe" | "onGeometryObserved" | "onStructuredSurfaceRetirement"
>) {
  const runtime = useAgentSessionWindowToolbarRuntime(agent, source);
  const rehost = useAgentSessionWindowRehost(agent.id, source);
  const { ended, recovery, signInRequired } = useAgentSessionWindowRecovery(
    agent,
    source,
  );
  // The terminal says it when it was attached to the session that ended.
  const [terminalSpeaks, setTerminalSpeaks] = useState(false);
  useFollowNewConversation(
    agent,
    useCallback(
      (next: string) => {
        if (isAgentOpenElsewhere(next, source)) return false;
        onFollow(next);
        return true;
      },
      [source, onFollow],
    ),
  );
  // One surface for the toolbar and the composer under the Conversation,
  // which takes the toolbar's launch pills.
  return (
    <AgentToolbarSurfaceProvider value={runtime.surface}>
      <NativeAgentToolbar agent={agent} binding={binding} runtime={runtime} />
      <div className="relative min-h-0 flex-1">
        <SessionRegion>
          {/* Disabled as the toolbar's View is, so both agree on what is
              presented, as in the pane: the launch pills sit in exactly one
              of them. */}
          <NativeAgentResponseView
            agent={agent}
            disabled={runtime.transitioning || runtime.conversationViewDisabled}
            rehost={rehost}
            launchSelection={runtime.launchSelection}
            setView={runtime.view.setView}
          >
            <TerminalView
              sessionId={binding.sessionId}
              providerHint={agent.provider}
              surfaceId={`agent-session:${agent.id}`}
              kind={agent.sessionKind}
              binding={binding}
              runtimeWorkingDirectory={agent.worktreePath}
              attachRecovery={recovery}
              onAttachRecoveryPresentationChange={setTerminalSpeaks}
              {...terminal}
            />
          </NativeAgentResponseView>
          {ended && !terminalSpeaks && (
            <StructuredTerminalRecoveryStatus
              error="session_exited"
              attachRecovery={recovery}
              signInRequired={signInRequired}
            />
          )}
          <ContinuedConversationNote agent={agent} />
        </SessionRegion>
      </div>
    </AgentToolbarSurfaceProvider>
  );
}

/** A Chat Agent's toolbar and conversation at the window's full size: the
 * pane's own view, driven by the surface the source pane publishes. The pane
 * keeps owning the session's side effects (activity, launch selection, pane
 * actions, account and View moves); this window reads and writes the same
 * backend session through its own registry lease, as the pane does. */
function AgentSessionWindowChat({
  agent,
  profile,
  source,
  onReady,
}: {
  agent: Agent;
  profile: AgentStructuredInteractionProfileV1;
  source: AgentSessionSource;
  onReady(): void;
}) {
  const session = useAgentChatSession(agent.id, profile);
  const runtime = useAgentSessionWindowChatRuntime(agent, source);
  return (
    <div className="min-h-0 flex-1">
      <StructuredAgentView
        agent={agent}
        session={session}
        runtime={runtime}
        onReady={onReady}
      />
    </div>
  );
}

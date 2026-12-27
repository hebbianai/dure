import { message as messageDialog } from "@tauri-apps/plugin-dialog";
import type { IDockviewPanelProps } from "dockview-react";
import { useCallback, useEffect, useRef } from "react";
import { RetiredLegacyPane } from "@/components/terminal/RetiredLegacyPane";
import {
  endedByItself,
  type HmuxSessionExitReceipt,
} from "@/lib/terminal/structuredTerminalRecord";
import { TerminalView } from "@/components/terminal/TerminalView";
import { useDetachedTerminalPane } from "@/components/terminal/useDetachedTerminalPane";
import { PaneRehostBoundary } from "@/components/workspace/PaneRehostBoundary";
import {
  useWorkspaceDurableLayoutCommit,
  useWorkspaceRuntimeDesktopId,
} from "@/components/workspace/WorkspaceRuntimeContext";
import { openSplitLauncherOn, paneSplitTargetForPanel } from "@/lib/workspace/pane/paneSplit";
import type { RemoteHmuxManagedStartedMarkerV1 } from "@/lib/hmux/remote/remoteHmuxCommandBridge";
import { resolveRemoteHmuxStandaloneController } from "@/lib/hmux/remote/remoteHmuxControllerResolution";
import { restoreStandaloneShell } from "@/lib/hmux/standalone/standaloneShellRestore";
import type { RemoteHmuxPaneTransitionV1 } from "@/lib/hmux/remote/remoteHmuxPaneTransition";
import {
  planRemoteHmuxExitTransition,
  planRemoteHmuxManagedTransition,
  remoteHmuxCommandBridgeSourceMatches,
  type RemoteHmuxManagedReturnV1,
  sameRemoteHmuxBinding,
} from "@/lib/hmux/remote/remoteHmuxRuntimeTransition";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { notifyTerminalEvent } from "@/lib/agents/agentAttentionNotifier";
import { t } from "@/lib/i18n";
import type {
  HmuxProviderConversationIdentity,
  HmuxWorkingDirectory,
} from "@/lib/ipc";
import { projectManagedPaneConversationIdentity } from "@/lib/terminal/managedPaneConversationIdentity";
import { replacePaneBinding } from "@/lib/terminal/paneBindingLineage";
import { projectShellPaneWorkingDirectory } from "@/lib/terminal/shellPaneWorkingDirectory";
import { terminalRuntimePresentationOwnerKey } from "@/lib/terminal/terminalRuntimePresentationOwner";
import {
  hmuxPaneConversationId,
  isHmuxPaneBinding,
  type HmuxPaneBindingV1,
  remoteHmuxManagedBinding,
  type TerminalPaneBindingV1,
} from "@/lib/terminal/terminalBinding";
import { dockPanelParameters } from "@/lib/workspace/dock/dockPanelParameters";
import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import { commitExplicitDockviewMutation } from "@/lib/workspace/dock/explicitDockviewCommit";
import { reportCommandPaneExit } from "@/lib/workspace/dock/openCommandTerminal";
import { closePanelById } from "@/lib/workspace/pane/paneCloseCoordinator";
import { PaneCommandError } from "@/lib/workspace/pane/paneCommandError";
import { paneViewCloseMenu } from "@/lib/workspace/pane/paneKillMenu";
import {
  paneTitleFromObservedTitle,
  terminalPaneTitle,
} from "@/lib/workspace/pane/paneTitle";
import { applyAutomaticPaneTitle } from "@/lib/workspace/pane/paneTitleOverrideStore";
import { useStore } from "@/store";

export interface TerminalPanelParams {
  sessionId: string;
  /** The folder the pane's shell is in (shellPaneWorkingDirectory.ts). */
  cwd?: string;
  /** The folder the pane opened its shell in, once the shell has left it. */
  launchCwd?: string;
  binding?: TerminalPaneBindingV1;
  remoteHmuxTransition?: RemoteHmuxPaneTransitionV1;
  remoteHmuxManagedReturn?: RemoteHmuxManagedReturnV1;
  /** Command panes only: close this pane when the command exits 0 instead of
   *  leaving a tombstone. Failures always keep the log visible. */
  closeOnSuccess?: boolean;
}

/** Local shell panel. Every live pane is an Hmux binding; the legacy PTY
 * command-launch lifecycle was retired 2026-08-16 alongside its runtime. */
export function TerminalPanel(props: IDockviewPanelProps<TerminalPanelParams>) {
  const { sessionId, cwd, binding } = props.params;
  const isHmux = isHmuxPaneBinding(binding);
  const desktopId = useWorkspaceRuntimeDesktopId();
  const commitWorkspaceLayout = useWorkspaceDurableLayoutCommit();
  const liveCwd = useStore((state) => state.sessionCwd[sessionId]);
  const terminalTitle = useStore((state) => state.sessionTitle[sessionId]);
  // The pane's own Host, from its binding: a remote standalone shell is
  // titled by the SSH host it runs on, a local one by "local".
  const paneHostId = binding?.source === "ssh" ? binding.hostId : undefined;
  const paneHostName = useStore((state) =>
    paneHostId
      ? state.sshHosts.find((host) => host.id === paneHostId)?.name
      : undefined,
  );
  const paneHostLabel =
    paneHostName ?? (paneHostId ? t("common.remote") : "local");
  const effectiveCwd = liveCwd || cwd;
  const paneContext = `pane=${props.api.id} session=${sessionId}${
    effectiveCwd ? ` cwd=${effectiveCwd}` : ""
  }`;
  useDetachedTerminalPane(props.api.id, isHmux ? paneContext : undefined);
  const paramsRef = useRef(props.params);
  paramsRef.current = props.params;
  const remoteTransitionInFlight = useRef(false);
  useEffect(() => {
    applyAutomaticPaneTitle(
      props.api,
      paneTitleFromObservedTitle(
        terminalTitle,
        terminalPaneTitle(paneHostLabel, effectiveCwd),
        hmuxPaneConversationId(binding),
      ),
    );
  }, [binding, effectiveCwd, paneHostLabel, props.api, terminalTitle]);

  const commitRemoteParameters = useCallback(
    (next: TerminalPanelParams) => {
      if (!desktopId) {
        throw new PaneCommandError("pane_changed", "Remote pane has no workspace");
      }
      // Dockview gives panel renderers a separate container API facade. Use
      // the registered workspace API for the durable mutation identity check.
      const api = getDockview(desktopId);
      if (!api) {
        throw new PaneCommandError(
          "pane_changed",
          "Remote pane changed before handoff",
        );
      }
      commitExplicitDockviewMutation({
        desktopId,
        api,
        mutate: () => {
          if (api.getPanel(props.api.id)?.api !== props.api) {
            throw new PaneCommandError(
              "pane_changed",
              "Remote pane changed before handoff",
            );
          }
          // Dockview merges parameter updates; explicit undefined values remove
          // completed return addresses from the serialized layout.
          props.api.updateParameters({
            ...next,
            remoteHmuxManagedReturn: next.remoteHmuxManagedReturn,
            remoteHmuxTransition: next.remoteHmuxTransition,
          });
        },
        targetChangedError: () =>
          new PaneCommandError(
            "pane_changed",
            "Remote pane changed before handoff",
          ),
      });
      paramsRef.current = next;
    },
    [desktopId, props.api],
  );

  const handleRemoteManagedStarted = useCallback(
    async (marker: RemoteHmuxManagedStartedMarkerV1) => {
      if (remoteTransitionInFlight.current) return;
      const current = paramsRef.current;
      const currentBinding = current.binding;
      const transition = current.remoteHmuxTransition;
      if (
        !remoteHmuxCommandBridgeSourceMatches(currentBinding, transition, marker)
      ) {
        return;
      }
      remoteTransitionInFlight.current = true;
      try {
        const managedBinding = remoteHmuxManagedBinding(
          marker.target.sessionId,
          marker.target.workspaceId,
          currentBinding.hostId,
          currentBinding.commandBridgeNonce,
          marker.target.sessionId,
          {
            runnerPrincipal: marker.target.runnerPrincipal,
            runnerInstance: marker.target.runnerInstance,
            channelEpoch: marker.target.channelEpoch,
            hostInstanceId: marker.target.hostInstanceId,
            terminalEpoch: marker.target.terminalEpoch,
          },
        );
        const resolution = await resolveRemoteHmuxStandaloneController(
          useStore.getState().sshHosts,
          managedBinding,
        );
        const plannedBinding = planRemoteHmuxManagedTransition(
          currentBinding,
          transition,
          marker,
          resolution.session,
        );
        if (
          !plannedBinding ||
          plannedBinding.sessionId !== managedBinding.sessionId ||
          plannedBinding.workspaceId !== managedBinding.workspaceId
        ) {
          throw new Error("remote_hmux_command_bridge_catalog_mismatch");
        }
        const latest = paramsRef.current;
        if (
          !remoteHmuxCommandBridgeSourceMatches(
            latest.binding,
            latest.remoteHmuxTransition,
            marker,
          ) ||
          !sameRemoteHmuxBinding(latest.binding, currentBinding) ||
          props.containerApi.getPanel(props.api.id)?.api !== props.api
        ) {
          throw new Error("remote_hmux_pane_changed_before_managed_handoff");
        }
        // The pane follows the managed Session its shell started and returns
        // to the shell when it exits: both go on with the same pane.
        const next = {
          ...replacePaneBinding(latest, managedBinding),
          remoteHmuxManagedReturn: {
            schemaVersion: 1 as const,
            sourceBinding: currentBinding,
            targetBinding: managedBinding,
          },
        };
        commitRemoteParameters(next);
      } catch (error) {
        await messageDialog(
          t("common.hmuxSwitch.failed", { error: String(error) }),
          { kind: "error" },
        );
      } finally {
        remoteTransitionInFlight.current = false;
      }
    },
    [commitRemoteParameters, props.api, props.containerApi],
  );

  const handleRemoteHmuxExit = useCallback(() => {
    const current = paramsRef.current;
    const planned = planRemoteHmuxExitTransition(
      current.binding,
      current.remoteHmuxTransition,
      current.remoteHmuxManagedReturn,
    );
    if (!planned) return false;
    const {
      remoteHmuxManagedReturn: _managedReturn,
      ...withoutManagedReturn
    } = current;
    const { remoteHmuxTransition: _transition, ...withoutTransition } =
      withoutManagedReturn;
    commitRemoteParameters({
      ...replacePaneBinding(withoutTransition, planned.binding),
      ...(planned.transition ? { remoteHmuxTransition: planned.transition } : {}),
    });
    return true;
  }, [commitRemoteParameters]);

  const handleHmuxSessionExit = useCallback(
    (receipt: HmuxSessionExitReceipt) => {
      reportCommandPaneExit(paramsRef.current.sessionId, receipt);
      // One-shot command panes close themselves on a clean exit — a finished
      // login/setup has nothing left to show. Any failure stays inspectable.
      if (paramsRef.current.closeOnSuccess && receipt.exitCode === 0) {
        props.api.close();
        return;
      }
      const { binding: current, sessionId: ended } = paramsRef.current;
      // A remote pane may go back to the shell its agent was started from.
      if (
        !(current?.runtime === "hmux_standalone_v1" && current.source === "local") &&
        handleRemoteHmuxExit()
      ) {
        return;
      }
      const { hmuxSessionMetadata, setHmuxSessionMetadata } = useStore.getState();
      const session = isHmuxPaneBinding(current)
        ? hmuxSessionMetadata[hmuxSessionMetadataKey(current.workspaceId, current.sessionId)]
        : undefined;
      // The pane's header and its row in Spaces say so at once, before the
      // Host lists the session as ended.
      if (session) setHmuxSessionMetadata({ ...session, lifecycle: "exited", health: "exited" });
      if (endedByItself(receipt)) {
        void notifyTerminalEvent(ended, "exited", t("app.notifications.terminalEnded"), `terminal-ended:${ended}`);
      }
    },
    [handleRemoteHmuxExit, props.api],
  );

  const handleProviderConversationIdentity = useCallback(
    (
      identity: HmuxProviderConversationIdentity,
      attachedBinding: HmuxPaneBindingV1,
    ) => {
      const current = paramsRef.current;
      const nextBinding = projectManagedPaneConversationIdentity(
        current.binding,
        attachedBinding,
        identity,
      );
      if (nextBinding === current.binding) return;
      const next = { ...current, binding: nextBinding };
      paramsRef.current = next;
      props.api.updateParameters(next);
      commitWorkspaceLayout?.();
    },
    [commitWorkspaceLayout, props.api],
  );

  const handleWorkingDirectory = useCallback(
    (
      workingDirectory: HmuxWorkingDirectory,
      attachedBinding: HmuxPaneBindingV1,
    ) => {
      if (!desktopId) return;
      const currentPanel = props.containerApi.getPanel(props.api.id);
      if (!currentPanel || currentPanel.api !== props.api) return;
      if (
        !projectShellPaneWorkingDirectory(
          dockPanelParameters(currentPanel),
          attachedBinding,
          workingDirectory.path,
        )
      ) {
        return;
      }
      try {
        const committed = commitExplicitDockviewMutation({
          desktopId,
          api: props.containerApi,
          mutate: () => {
            const livePanel = props.containerApi.getPanel(props.api.id);
            if (!livePanel || livePanel.api !== props.api) {
              throw new PaneCommandError(
                "pane_changed",
                `terminal pane ${props.api.id} changed before cwd projection`,
              );
            }
            const next = projectShellPaneWorkingDirectory(
              dockPanelParameters(livePanel),
              attachedBinding,
              workingDirectory.path,
            );
            if (!next) return undefined;
            livePanel.api.updateParameters(next);
            return next;
          },
          targetChangedError: () =>
            new PaneCommandError(
              "pane_changed",
              `terminal pane ${props.api.id} changed before cwd projection`,
            ),
        });
        if (committed) {
          paramsRef.current = committed as unknown as TerminalPanelParams;
        }
      } catch (error) {
        console.warn("Failed to persist terminal working directory", error);
      }
    },
    [desktopId, props.api, props.containerApi],
  );

  if (!isHmux) {
    // The legacy PTY runtime is retired (2026-08-16): a non-hmux binding can
    // only come from a persisted pre-migration pane. Render the dead-end
    // notice and keep every legacy spawn/exit affordance unreachable.
    return <RetiredLegacyPane onClose={() => props.api.close()} />;
  }

  return (
    <PaneRehostBoundary pane={props.api}>
      <TerminalView
        sessionId={sessionId}
        kind="pty"
        binding={binding}
        attachRecovery={
          binding?.runtime === "hmux_standalone_v1" &&
          binding.source === "local"
            ? {
                ownerKey: JSON.stringify([terminalRuntimePresentationOwnerKey(binding), effectiveCwd]),
                automatic: true,
                intent: "start_fresh",
                context: paneContext,
                // A dead shell comes back as a fresh shell in its folder.
                resume: async () => {
                  await restoreStandaloneShell(
                    {
                      readParameters: () =>
                        paramsRef.current as unknown as Record<string, unknown>,
                      persistParameters: (next) => {
                        paramsRef.current = next as unknown as TerminalPanelParams;
                        props.api.updateParameters(next);
                        commitWorkspaceLayout?.();
                      },
                    },
                    binding,
                  );
                },
              }
            : undefined
        }
        runtimeWorkingDirectory={cwd}
        paneApi={props.api}
        alertsWhileReleased
        onRemoteManagedStarted={(marker) =>
          void handleRemoteManagedStarted(marker)
        }
        onProviderConversationIdentity={handleProviderConversationIdentity}
        onWorkingDirectory={handleWorkingDirectory}
        onHmuxSessionExit={handleHmuxSessionExit}
        onSplit={(direction) =>
          openSplitLauncherOn(
            props.containerApi,
            paneSplitTargetForPanel(props.api, props.params),
            { referencePanel: props.api.id, direction },
          )
        }
        {...paneViewCloseMenu({
          panelId: props.api.id,
          desktopId: desktopId ?? undefined,
          title: props.api.title,
          params: props.params,
          close: () => closePanelById(props.api.id, desktopId ?? undefined),
        })}
      />
    </PaneRehostBoundary>
  );
}

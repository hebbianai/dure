// SpacesPane store wiring: subscriptions project the existing authorities;
// stable accessors read current state when a handler runs.
import { useMemo } from "react";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { selectUnopenedAgents } from "@/lib/workspace/layout/agentPaneLocations";
import {
  createSpacesAttentionSelector,
  createSpacesRuntimeSelector,
} from "@/lib/spaces/spacesRuntimeProjection";
import type { HiddenPaneRecord } from "@/lib/workspace/pane/hiddenPanesStore";
import { type AppState, useStore } from "@/store";
import type { Agent, Provider } from "@/types";

/** Handler-time read of the active desktop id — an access, not a subscription. */
const readActiveDesktopId = () => useStore.getState().activeDesktopId;

/** Whether one desktop is the active one. A boolean subscription per heading,
 *  so a space switch re-renders the two headings it changes and nothing else. */
export function useIsActiveDesktop(desktopId: string): boolean {
  return useStore((state) => state.activeDesktopId === desktopId);
}

export const readAgents = () => useStore.getState().agents;

// ── Repository quick-add reads (consumed by useRepositoryQuickAdd) ──────────
// All handler-time: the quick-add callbacks must keep one identity for the
// whole pane's life, or every memoized repository group re-renders whenever an
// account, host, or project record changes.

/** The registered project for a folder, registering it on demand. */
export const ensureProjectForPath: AppState["ensureProjectForPath"] = (
  path,
  hostId,
) => useStore.getState().ensureProjectForPath(path, hostId);

export const readSshHosts = () => useStore.getState().sshHosts;
export const readAgentPanePreferences = () => useStore.getState().uiPrefs;

/** Credential profiles and the provider's active one — quick-add launches
 *  under the same account the dialog would have preselected. */
export const readAccounts = () => useStore.getState().accounts;

export const readActiveAccountId = (provider: Provider) =>
  useStore.getState().activeAccounts[provider];

/** The space that will host a quick-added pane, resolved at launch time. */
export const readSpaceById = (spaceId: string) =>
  useStore.getState().spaces.find((space) => space.id === spaceId);

export function useSpacesPaneState() {
  const agents = useStore((state) => state.agents);
  const desktops = useStore((state) => state.desktops);
  const projects = useStore((state) => state.projects);
  const pinnedPanes = useStore((state) => state.pinnedPanes);
  const activeDesktopId = useStore((state) => state.activeDesktopId);
  const setActiveDesktop = useStore((state) => state.setActiveDesktop);
  // 저장소 머리행 SSH 배지의 툴팁 — 원격 host id를 사람이 읽는 이름으로.
  const sshHosts = useStore((state) => state.sshHosts);
  return {
    agents, desktops, projects, pinnedPanes, activeDesktopId,
    setActiveDesktop,
    sshHosts,
    readActiveDesktopId,
    readAgents,
  };
}

/** Keep hidden unopened candidates in scope so a new episode can reveal them.
 * Hidden panes already have rows in useSpaces and are excluded here. */
export function useUnopenedAgentsState(
  agents: readonly Agent[],
  openAgentIds: ReadonlySet<string>,
  hiddenPaneIds: Readonly<Record<string, HiddenPaneRecord>>,
) {
  const { candidates, selectRuntime, selectAttention } = useMemo(() => {
    const candidates = selectUnopenedAgents(agents, openAgentIds).filter(
      (agent) => !(agent.id in hiddenPaneIds),
    );
    const ids = candidates.map((agent) => agent.id);
    return {
      candidates,
      selectRuntime: createSpacesRuntimeSelector([], ids),
      selectAttention: createSpacesAttentionSelector(ids),
    };
  }, [agents, openAgentIds, hiddenPaneIds]);
  const { agentActivity: activity } = useStore(selectRuntime);
  const attention = useAgentAttention(selectAttention);
  return { candidates, activity, attention };
}

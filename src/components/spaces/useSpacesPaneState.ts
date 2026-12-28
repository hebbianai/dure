// SpacesPane store wiring: subscriptions project the existing authorities;
// stable accessors read current state when a handler runs.
import { type AppState, useStore } from "@/store";
import type { Provider } from "@/types";

/** Whether one desktop is the active one. A boolean subscription per heading,
 *  so a space switch re-renders the two headings it changes and nothing else. */
export function useIsActiveDesktop(desktopId: string): boolean {
  return useStore((state) => state.activeDesktopId === desktopId);
}

export const readAgents = () => useStore.getState().agents;

/** The registered project for a folder, registering it on demand. */
export const ensureProjectForPath: AppState["ensureProjectForPath"] = (
  path,
  hostId,
) => useStore.getState().ensureProjectForPath(path, hostId);

export const useSpaceSshHosts = () => useStore((state) => state.sshHosts);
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
  const sshHosts = useSpaceSshHosts();
  return {
    agents, desktops, projects, pinnedPanes, activeDesktopId,
    setActiveDesktop,
    sshHosts,
    readAgents,
  };
}

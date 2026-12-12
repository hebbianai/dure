// SshPane's designated store-wiring point (cluster wiring hook). Every
// global-store subscription the remote explorer tab needs lives here; the
// component consumes the returned values and keeps rendering only. Each
// selector stays its own useStore subscription so rerender semantics match
// the previous inline wiring exactly.
import { refreshFollowedSshHosts } from "@/lib/ssh/sshConfigRouteLifecycle";
import { useStore } from "@/store";

/** Updates the shown address of every Host that goes where its alias leads. */
const refreshFollowedAddresses = () =>
  refreshFollowedSshHosts(useStore.getState().sshHosts).catch((error) => {
    console.error("[ssh config alias]", error);
  });

export function useSshPaneState() {
  const sshHosts = useStore((s) => s.sshHosts);
  const projects = useStore((s) => s.projects);
  const activeDesktopId = useStore((s) => s.activeDesktopId);
  return {
    sshHosts,
    projects,
    activeDesktopId,
    refreshFollowedAddresses,
  };
}

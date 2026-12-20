import { useHubFileDiff } from "@/components/hub/useHubFileDiff";
import { useHubGitStatus } from "@/components/hub/useHubGitStatus";
import { useHubSessionLocations } from "@/components/hub/useHubSessionLocations";
import { useHubSidebarLayout } from "@/components/hub/useHubSidebarLayout";
import { hubSetSidebarLayout } from "@/lib/ipc/system";

/** Follow the window's sessions even with the sidebar closed. Keep these
 * subscriptions off the shell so a Host report doesn't redraw the window. */
export function HubSessionBridge() {
	useHubSidebarLayout(hubSetSidebarLayout);
	const locations = useHubSessionLocations();
	useHubGitStatus(locations);
	useHubFileDiff(locations);
	return null;
}

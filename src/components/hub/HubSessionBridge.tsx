import { HubModelOffers } from "@/components/hub/HubModelOffers";
import { useHubFileDiff } from "@/components/hub/useHubFileDiff";
import { useHubGitStatus } from "@/components/hub/useHubGitStatus";
import { useHubSessionLocations } from "@/components/hub/useHubSessionLocations";
import { useHubSidebarLayoutForSpaces } from "@/components/hub/useHubSidebarLayout";
import { useSpaces } from "@/components/spaces/useSpaces";
import { hubSetSidebarLayout } from "@/lib/ipc/system";

/** Follow the window's sessions even with the sidebar closed. Keep these
 * subscriptions off the shell so a Host report doesn't redraw the window. */
export function HubSessionBridge() {
	const spaces = useSpaces();
	useHubSidebarLayoutForSpaces(hubSetSidebarLayout, spaces);
	const locations = useHubSessionLocations(spaces);
	useHubGitStatus(locations);
	useHubFileDiff(locations);
	return <HubModelOffers />;
}

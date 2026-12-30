import { useChannelsTabShown } from "@/components/team/TeamSpaceRoot";
import { railViewShownTab } from "@/lib/sidebar/railViews";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";

/** A saved Channels tab falls back to Spaces while the team space is
 * unavailable. The rail and panel must agree without changing the saved tab. */
export function useEffectiveSidebarTab(): string {
	const tab = useWindowSidebarStore((state) => state.tab);
	const teamSpace = useChannelsTabShown();
	return railViewShownTab(tab, { teamSpace });
}

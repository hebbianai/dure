import { basicFoldedSettingsPages } from "@/components/settings/settingsNav";
import { useChannelsTabShown } from "@/components/team/TeamSpaceRoot";
import { railView, railViewOpens } from "@/lib/sidebar/railViews";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import {
	type InterfaceMode,
	resolveEffectiveInterfaceMode,
} from "@/lib/workspace/pane/interfaceMode";
import { useStore } from "@/store";

/** The one read point for the basic|pro interface mode outside the agent
 * toolbar projection — sidebar and pane surfaces that fold away in basic
 * mode all resolve the same stored preference and build policy here. */
export function useInterfaceMode(): InterfaceMode {
	return useStore(
		(state) => resolveEffectiveInterfaceMode(state.uiPrefs?.interfaceMode).mode,
	);
}

/** Sidebar tab as the window can show it: a persisted selection of a view
 * that cannot open here (lib/sidebar/railViews: Basic folds Automations,
 * Channels needs the team space) reads as "spaces" — the stored value is
 * untouched and returns when the view can open again. Rail and panel must
 * both consume this so the selected chip and the rendered panel cannot
 * disagree. */
export function useEffectiveSidebarTab(): string {
	const mode = useInterfaceMode();
	const tab = useWindowSidebarStore((state) => state.tab);
	const teamSpace = useChannelsTabShown();
	const view = railView(tab);
	return view && !railViewOpens(view, { mode, teamSpace }) ? "spaces" : tab;
}

const NO_FOLDED_PAGES: ReadonlySet<import("@/components/settings/settingsNav").PageId> =
	new Set();
const BASIC_FOLDED_PAGES = basicFoldedSettingsPages();

/** Basic folds advanced navigation, not core AI setup or page routing. */
export function useBasicFoldedSettingsPages(): ReadonlySet<
	import("@/components/settings/settingsNav").PageId
> {
	const mode = useInterfaceMode();
	return mode === "pro" ? NO_FOLDED_PAGES : BASIC_FOLDED_PAGES;
}

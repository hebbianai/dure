// The rail's one store touchpoint for which views it shows (#2847, #4620): it
// reads each view's signals, places every view through lib/sidebar/railViews
// and writes explicit pin/hide marks. ActivityRail only renders what this returns.
import { useMemo } from "react";
import { useChannelsTabShown } from "@/components/team/TeamSpaceRoot";
import { useInterfaceMode } from "@/components/workspace/useInterfaceMode";
import type { DurePluginViewContainer } from "@/lib/plugins/durePlugins";
import { pluginSidebarContainerKey } from "@/lib/plugins/pluginSidebarSelection";
import { usePluginsEnabled } from "@/lib/plugins/usePluginPermissionWorkspace";
import { pluginWorkspaceContext } from "@/lib/plugins/pluginWorkspace";
import {
	GITHUB_PLUGIN_ID,
	RAIL_VIEWS_EXPLICIT_VERSION,
	type RailViewId,
	type RailViewPlace,
	railView,
	railViewAvailable,
	railViewPlace,
	railViewRule,
	withRailViewMark,
} from "@/lib/sidebar/railViews";
import { isMainWindow } from "@/lib/workspace/window/windows";
import { useStore } from "@/store";

function markRailView(key: string, mark: "shown" | "hidden") {
	const state = useStore.getState();
	if (
		state.uiPrefs.railViews[key] === mark &&
		state.uiPrefs.railViewsVersion === RAIL_VIEWS_EXPLICIT_VERSION
	) {
		return;
	}
	state.setUiPrefs({
		railViews: withRailViewMark(state.uiPrefs.railViews, key, mark),
		railViewsVersion: RAIL_VIEWS_EXPLICIT_VERSION,
	});
}

/** The plugin views a person can see here: GitHub's, which needs no turning
 * on, and any other once its plugin is turned on for this local workspace.
 * The rail, "More" and search read this one gate; it grants no access. */
export function usePluginViewsShown(
	containers: readonly DurePluginViewContainer[],
): DurePluginViewContainer[] {
	const focus = useStore((state) => state.focusCtx);
	const projects = useStore((state) => state.projects);
	const workspaceRoot = useMemo(() => {
		const workspace = pluginWorkspaceContext(focus, projects);
		return workspace?.source === "local" ? workspace.root : null;
	}, [focus, projects]);
	const enabled = usePluginsEnabled(
		containers
			.map((contribution) => contribution.plugin.manifest.id)
			.filter((id) => id !== GITHUB_PLUGIN_ID),
		workspaceRoot,
	);
	return useMemo(
		() =>
			containers.filter(
				({ plugin }) =>
					plugin.manifest.id === GITHUB_PLUGIN_ID || enabled.has(plugin.manifest.id),
			),
		[containers, enabled],
	);
}

export interface RailViewsProjection {
	place: (id: RailViewId) => RailViewPlace;
	/** The plugin views the person can see, those placed at `place`. */
	plugins: (place: RailViewPlace) => DurePluginViewContainer[];
	/** Explicitly pins a view's icon onto the rail: a view id or a plugin view's key. */
	keep: (key: string) => void;
	hide: (key: string) => void;
}

export function useRailViews({
	pluginContainers,
	waiting,
}: {
	pluginContainers: readonly DurePluginViewContainer[];
	/** Views that hold something waiting for the person, such as a count. */
	waiting: ReadonlySet<RailViewId>;
}): RailViewsProjection {
	const marks = useStore((state) => state.uiPrefs.railViews);
	const shownPlugins = usePluginViewsShown(pluginContainers);
	const mode = useInterfaceMode();
	const channels = useChannelsTabShown();
	const main = isMainWindow();
	const available = (id: RailViewId) => {
		const view = railView(id);
		return (
			view !== undefined &&
			railViewAvailable(view, { mode, teamSpace: channels, mainWindow: main })
		);
	};
	return {
		place: (id) => {
			const view = railView(id);
			return view
				? railViewPlace(railViewRule(view, main), marks[id], {
						available: available(id),
						waiting: waiting.has(id),
					})
				: "none";
		},
		// Plugin views start in "More" until explicitly pinned.
		plugins: (place) =>
			shownPlugins.filter(
				(contribution) =>
					railViewPlace(
						"more",
						marks[pluginSidebarContainerKey(contribution)],
						{ available: true },
					) === place,
			),
		keep: (key) => markRailView(key, "shown"),
		hide: (key) => markRailView(key, "hidden"),
	};
}

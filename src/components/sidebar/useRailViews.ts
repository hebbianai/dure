// The rail's one store touchpoint for which views it shows (#2847): it reads
// each view's signals, places every view through lib/sidebar/railViews and
// writes the marks. ActivityRail only renders what this returns.
import { useEffect, useState } from "react";
import { useChannelsTabShown } from "@/components/team/TeamSpaceRoot";
import { useBasicFoldedRailTabs } from "@/components/workspace/useInterfaceMode";
import { createScheduleClient } from "@/lib/ipc/dureSchedule";
import { createSlackConnectorClient } from "@/lib/ipc/slackConnector";
import type { DurePluginViewContainer } from "@/lib/plugins/durePlugins";
import { pluginSidebarContainerKey } from "@/lib/plugins/pluginSidebarSelection";
import {
	GITHUB_PLUGIN_VIEW_KEY,
	RAIL_VIEWS,
	type RailViewId,
	type RailViewPlace,
	railViewMarksKeptForContent,
	railViewPlace,
	withRailViewMark,
} from "@/lib/sidebar/railViews";
import { isMainWindow } from "@/lib/workspace/window/windows";
import { useStore } from "@/store";

async function hasSchedule(): Promise<boolean> {
	return (await createScheduleClient().list()).schedules.length > 0;
}

/** Whether a Slack mention has brought Dure Tag a task, on the server its
 * pane reads. */
async function hasTagTask(): Promise<boolean> {
	const profileId = useStore.getState().uiPrefs.slackTeamProfileId;
	const client = createSlackConnectorClient({ profileId });
	const { connections, authority } = await client.list();
	for (const connection of connections) {
		const tasks = await client.tasks(connection.config.teamId, authority);
		if (tasks.length > 0) return true;
	}
	return false;
}

/** Asks once, while `asking`, whether a view whose items live on the backend
 * has one. A failed read finds nothing: the view stays in "More". */
function useFoundOnce(asking: boolean, find: () => Promise<boolean>): boolean {
	const [found, setFound] = useState(false);
	useEffect(() => {
		if (!asking) return;
		let current = true;
		Promise.resolve()
			.then(find)
			.then(
				(value) => {
					if (current && value) setFound(true);
				},
				() => undefined,
			);
		return () => {
			current = false;
		};
	}, [asking, find]);
	return found;
}

function markRailView(key: string, mark: "shown" | "hidden") {
	const state = useStore.getState();
	if (state.uiPrefs.railViews[key] === mark) return;
	state.setUiPrefs({ railViews: withRailViewMark(state.uiPrefs.railViews, key, mark) });
}

export interface RailViewsProjection {
	place: (id: RailViewId) => RailViewPlace;
	pluginPlace: (contribution: DurePluginViewContainer) => RailViewPlace;
	/** Keeps a view's icon on the rail: a view id or a plugin view's key. */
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
	const folded = useBasicFoldedRailTabs();
	const channels = useChannelsTabShown();
	// Work belongs to the main window, like Next up: it reveals agents into
	// that window's Spaces. The main window alone keeps views for content.
	const main = isMainWindow();
	const available = (id: RailViewId) =>
		!folded.has(id) && (id !== "work" || main) && (id !== "channels" || channels);
	const asking = (id: RailViewId) => main && available(id) && !marks[id];
	const server = useStore((state) => state.sshHosts.length > 0);
	const schedule = useFoundOnce(asking("automations"), hasSchedule);
	const task = useFoundOnce(asking("tag"), hasTagTask);
	const content: Partial<Record<RailViewId, boolean>> = {
		channels,
		ssh: server,
		automations: schedule,
		tag: task,
		// A plugin the person added, not one that comes with Dure.
		extension: pluginContainers.some(
			(contribution) => contribution.plugin.distribution === "installed",
		),
	};
	const keptForContent = RAIL_VIEWS.filter(
		(view) => view.rule === "content" && available(view.id) && content[view.id],
	)
		.map((view) => view.id)
		.join(" ");
	useEffect(() => {
		if (!main || !keptForContent) return;
		const state = useStore.getState();
		const next = railViewMarksKeptForContent(
			state.uiPrefs.railViews,
			keptForContent.split(" "),
		);
		if (next) state.setUiPrefs({ railViews: next });
	}, [main, keptForContent]);
	return {
		place: (id) => {
			const view = RAIL_VIEWS.find((entry) => entry.id === id);
			return view
				? railViewPlace(view.rule, marks[id], {
						available: available(id),
						content: content[id],
						waiting: waiting.has(id),
					})
				: "none";
		},
		// A plugin's own view shows once the person turned the plugin on for
		// this workspace (PluginRailItem); GitHub needs no turning on.
		pluginPlace: (contribution) => {
			const key = pluginSidebarContainerKey(contribution);
			return railViewPlace(
				key === GITHUB_PLUGIN_VIEW_KEY ? "more" : "content",
				marks[key],
				{ available: true, content: true },
			);
		},
		keep: (key) => markRailView(key, "shown"),
		hide: (key) => markRailView(key, "hidden"),
	};
}

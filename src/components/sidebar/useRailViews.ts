// The rail's one store touchpoint for which views it shows (#2847): it reads
// each view's signals, places every view through lib/sidebar/railViews and
// writes the marks. ActivityRail only renders what this returns.
import { useEffect, useMemo, useState } from "react";
import { useChannelsTabShown } from "@/components/team/TeamSpaceRoot";
import { useInterfaceMode } from "@/components/workspace/useInterfaceMode";
import { createScheduleClient } from "@/lib/ipc/dureSchedule";
import { createSlackConnectorClient } from "@/lib/ipc/slackConnector";
import type { DurePluginViewContainer } from "@/lib/plugins/durePlugins";
import { pluginSidebarContainerKey } from "@/lib/plugins/pluginSidebarSelection";
import { usePluginsEnabled } from "@/lib/plugins/usePluginPermissionWorkspace";
import { pluginWorkspaceContext } from "@/lib/plugins/pluginWorkspace";
import {
	GITHUB_PLUGIN_ID,
	RAIL_VIEWS,
	type RailViewId,
	type RailViewPlace,
	railView,
	railViewAvailable,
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

/** Asks, while `asking`, whether a view whose items live on the backend has
 * one: once now, and again each time the window comes back, since items come
 * while the app runs (a Slack mention, a schedule an agent made). A failed
 * read finds nothing: the view stays in "More". */
function useFound(asking: boolean, find: () => Promise<boolean>): boolean {
	const [found, setFound] = useState(false);
	useEffect(() => {
		if (!asking) return;
		let current = true;
		const ask = () => {
			Promise.resolve()
				.then(find)
				.then(
					(value) => {
						if (current && value) setFound(true);
					},
					() => undefined,
				);
		};
		ask();
		window.addEventListener("focus", ask);
		return () => {
			current = false;
			window.removeEventListener("focus", ask);
		};
	}, [asking, find]);
	return found;
}

function markRailView(key: string, mark: "shown" | "hidden") {
	const state = useStore.getState();
	if (state.uiPrefs.railViews[key] === mark) return;
	state.setUiPrefs({ railViews: withRailViewMark(state.uiPrefs.railViews, key, mark) });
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
	const shownPlugins = usePluginViewsShown(pluginContainers);
	const mode = useInterfaceMode();
	const channels = useChannelsTabShown();
	// The main window alone keeps views for content.
	const main = isMainWindow();
	const available = (id: RailViewId) => {
		const view = railView(id);
		return (
			view !== undefined &&
			railViewAvailable(view, { mode, teamSpace: channels, mainWindow: main })
		);
	};
	const asking = (id: RailViewId) => main && available(id) && !marks[id];
	const server = useStore((state) => state.sshHosts.length > 0);
	const schedule = useFound(asking("automations"), hasSchedule);
	const task = useFound(asking("tag"), hasTagTask);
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
			const view = railView(id);
			return view
				? railViewPlace(view.rule, marks[id], {
						available: available(id),
						content: content[id],
						waiting: waiting.has(id),
					})
				: "none";
		},
		// GitHub's view starts in "More"; another plugin's, on the rail.
		plugins: (place) =>
			shownPlugins.filter(
				(contribution) =>
					railViewPlace(
						contribution.plugin.manifest.id === GITHUB_PLUGIN_ID ? "more" : "content",
						marks[pluginSidebarContainerKey(contribution)],
						{ available: true, content: true },
					) === place,
			),
		keep: (key) => markRailView(key, "shown"),
		hide: (key) => markRailView(key, "hidden"),
	};
}

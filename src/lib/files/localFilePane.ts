import { localFilePanePath } from "../../../cli/lib/contracts/local-file-pane.mjs";
import { openFileViewerOn } from "@/lib/files/fileViewerPane";
import { waitForDesktopDockview } from "@/lib/workspace/dock/dockRegistry";
import { commitExplicitDockviewMutation } from "@/lib/workspace/dock/explicitDockviewCommit";
import { useHiddenFilePanes } from "@/lib/workspace/pane/hiddenFilePanesStore";
import { PaneCommandError } from "@/lib/workspace/pane/paneCommandError";
import { useStore } from "@/store";

/** The GUI opener owns reuse, hidden panes, drafts and the renderer. The
 * receipt confirms placement; loading and read errors belong to the viewer.
 * The Space's layout is saved with the pane here: a request can come while
 * another window has the keyboard, and only the window that has it saves a
 * layout by itself (Workspace.tsx). */
export async function openLocalFilePane(spaceId: string, path: string) {
	const target = {
		source: "local" as const,
		path: localFilePanePath(path, { absolute: true }),
	};
	const state = useStore.getState();
	if (!state.spaces.some((space) => space.id === spaceId)) {
		throw new PaneCommandError(
			"space_not_found",
			`Space ${spaceId} does not exist`,
		);
	}
	state.setActiveSpace(spaceId, "reveal");
	const api = await waitForDesktopDockview(spaceId);
	if (!api)
		throw new Error(
			`Space ${spaceId} is not mounted; to show the file in front instead, use: dure client pane open file PATH --window`,
		);
	const existingIds = new Set(api.panels.map((pane) => pane.id));
	const hidden = useHiddenFilePanes.getState().hidden;
	try {
		const pane = commitExplicitDockviewMutation({
			desktopId: spaceId,
			api,
			mutate: () => openFileViewerOn(api, target),
			targetChangedError: () =>
				new PaneCommandError(
					"pane_changed",
					`Space ${spaceId} changed before the file pane was saved`,
				),
		});
		return {
			panelId: pane.id,
			component: pane.api.component,
			file: target,
			mounted: true,
			reused: existingIds.has(pane.id),
		};
	} catch (error) {
		// The layout is back as it was. A hidden pane that the opener had
		// brought back is hidden again, so its record comes back with it.
		useHiddenFilePanes.setState({ hidden });
		throw error;
	}
}

import { rehostManagedBuild } from "@/lib/sessions/managed/managedBuildRehostWorkflow";
import type { RemoteHmuxManagedPaneBindingV1 } from "@/lib/terminal/terminalBinding";
import {
	beginPaneActionProgress,
	paneActionPending,
} from "@/lib/workspace/pane/paneActionRegistry";

/** Replaces the runtime a pane presents, one replacement per pane at a
 * time: the pane shows it in progress until it settles, whichever control
 * asked for it. */
export async function runPaneRehost<Result>(
	paneId: string,
	replace: () => Promise<Result>,
): Promise<Result> {
	if (paneActionPending(paneId, "rehost")) {
		throw new Error("Hmux pane rehost action is already running");
	}
	const finishProgress = beginPaneActionProgress(paneId, "rehost");
	try {
		return await replace();
	} finally {
		finishProgress();
	}
}

/** Rehosts the managed runtime a pane presents on the current Hmux build,
 * carrying its conversation over: the pane menu's Rehost on current build,
 * which an Agent's composer also offers while its Host predates what the
 * person asked for. */
export async function rehostPaneOnCurrentBuild(
	source: string | RemoteHmuxManagedPaneBindingV1,
	paneId: string,
): Promise<void> {
	await runPaneRehost(paneId, () => rehostManagedBuild(source, paneId));
}

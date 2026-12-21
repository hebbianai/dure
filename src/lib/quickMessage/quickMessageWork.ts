// What the quick message box's host (#3098) reads of Work and asks of it in
// the main window: Work's rows as recipients, and Work's New box.
import { requestQuickDispatch } from "@/lib/agents/quickDispatch/quickDispatchActivation";
import { t } from "@/lib/i18n";
import { type QuickTarget, quickTargets } from "@/lib/quickMessage/quickMessageModel";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { readWorkListedRows } from "@/lib/work/workListedRows";
import { workRowBox } from "@/lib/work/workRowBox";
import { bringWindowForward } from "@/lib/workspace/window/bringWindowForward";
import { useStore } from "@/store";

/** Work's rows, with the box Work shows for each. */
export function readQuickTargets(): readonly QuickTarget[] {
	const runtime = useStore.getState().sessionAgentRuntimeState;
	const list = directConversations();
	return quickTargets(readWorkListedRows().rows, {
		boxOf: (row) => workRowBox(row, row.app && runtime[row.app.sessionId]),
		filesOn: (profile) => list.workspaceOf(profile)?.files !== undefined,
		withDetail: (name, detail) => t("app.menuBar.rowDetail", { name, detail }),
	});
}

/** Work's New box, in this window brought forward. */
export async function openNewAgent(): Promise<void> {
	await bringWindowForward();
	requestQuickDispatch();
}

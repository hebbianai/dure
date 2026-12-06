import type { DockviewApi } from "dockview-react";
import { useEffect, useState } from "react";
import {
	useAgentsManagedBy,
	usePaneRelationKey,
} from "@/components/agents/useAgentRelations";
import { Titled } from "@/components/ui/tooltip";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { workersWithoutPane } from "@/lib/agents/relations/workersWithoutPane";
import { t } from "@/lib/i18n";
import { showWorkersInWorkView } from "@/lib/work/showWorkersInWorkView";
import { findAgentPanel } from "@/lib/workspace/dock/dockPanelParameters";

/** A quiet "+N workers" chip on a lead's pane header: the lead's live
 * workers with no pane in this Space, such as those its worker column had no
 * readable cell for (#1304). It opens the lead's list of them in the Work
 * view; swapping one into the grid stays a person's choice. */
export function PaneWorkersChip({
	api,
	desktopId,
	panelId,
	agentId,
}: {
	/** The Space's Dockview. */
	api: DockviewApi;
	desktopId: string;
	panelId: string;
	/** The Agent the pane shows, if it shows one. */
	agentId?: string;
}) {
	const leadKey = usePaneRelationKey({ desktopId, panelId, agentId });
	const workers = useAgentsManagedBy(leadKey);
	if (leadKey === undefined || workers.length === 0) return null;
	return <WorkersChip leadKey={leadKey} workers={workers} api={api} />;
}

/** Mounted only on a lead's header, so other panes subscribe to nothing. */
function WorkersChip({
	leadKey,
	workers,
	api,
}: {
	leadKey: string;
	workers: readonly string[];
	api: DockviewApi;
}) {
	const displayStates = useAgentAttention((state) => state.displayStates);
	const [count, setCount] = useState(0);
	useEffect(() => {
		const sync = () =>
			setCount(
				workersWithoutPane(
					workers,
					(agentId) => findAgentPanel(api, agentId) !== undefined,
					displayStates,
				).length,
			);
		sync();
		const added = api.onDidAddPanel(sync);
		const removed = api.onDidRemovePanel(sync);
		return () => {
			added.dispose();
			removed.dispose();
		};
	}, [api, workers, displayStates]);
	if (count === 0) return null;
	return (
		<Titled title={t("workspace.pane.workersWithoutPane.title")}>
			<button
				type="button"
				data-pane-workers-chip=""
				className="-ml-1.5 flex h-[22px] shrink-0 items-center rounded-sm px-1.5 text-meta leading-4 whitespace-nowrap text-muted-foreground transition-colors duration-150 hover:bg-glass-tint-hover hover:text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
				onPointerDown={(event) => event.stopPropagation()}
				onClick={(event) => {
					event.stopPropagation();
					showWorkersInWorkView(leadKey);
				}}
			>
				{count === 1
					? t("workspace.pane.workersWithoutPane.one")
					: t("workspace.pane.workersWithoutPane.other", { n: count })}
			</button>
		</Titled>
	);
}

import type { DockviewApi } from "dockview-react";
import { useEffect, useState } from "react";
import { managedNeedYouText } from "@/components/agents/AgentRow";
import { ActivityDot } from "@/components/agents/StatusBits";
import {
	useAgentsManagedBy,
	usePaneRelationKey,
} from "@/components/agents/useAgentRelations";
import { useNeedsPerson } from "@/components/agents/useNeedsPerson";
import { Titled } from "@/components/ui/tooltip";
import { listedDisplayStates, useAgentAttention } from "@/lib/agents/agentAttentionStore";
import {
	type WorkersWithoutPane,
	workersWithoutPane,
} from "@/lib/agents/relations/workersWithoutPane";
import { t } from "@/lib/i18n";
import { showWorkersInWorkView } from "@/lib/work/showWorkersInWorkView";
import { findAgentPanel } from "@/lib/workspace/dock/dockPanelParameters";

/** A quiet "+N workers" chip on a lead's pane header: the lead's live
 * workers with no pane in this Space, such as those its worker column had no
 * readable cell for (#1304). When a person is needed for any of them, it
 * says how many after the count, behind the attention mark. It opens the lead's list of them in the Work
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

const NONE: WorkersWithoutPane = { count: 0, needsPerson: 0 };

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
	const displayStates = useAgentAttention(listedDisplayStates);
	const needsPerson = useNeedsPerson();
	const [paneless, setPaneless] = useState<WorkersWithoutPane>(NONE);
	useEffect(() => {
		const sync = () => {
			const next = workersWithoutPane(
				workers,
				(agentId) => findAgentPanel(api, agentId) !== undefined,
				displayStates,
				needsPerson,
			);
			setPaneless((previous) =>
				previous.count === next.count &&
				previous.needsPerson === next.needsPerson
					? previous
					: next,
			);
		};
		sync();
		const added = api.onDidAddPanel(sync);
		const removed = api.onDidRemovePanel(sync);
		return () => {
			added.dispose();
			removed.dispose();
		};
	}, [api, workers, displayStates, needsPerson]);
	const { count } = paneless;
	if (count === 0) return null;
	const workersText =
		count === 1
			? t("workspace.pane.workersWithoutPane.one")
			: t("workspace.pane.workersWithoutPane.other", { n: count });
	const needText =
		paneless.needsPerson > 0
			? managedNeedYouText(paneless.needsPerson)
			: undefined;
	return (
		<Titled title={t("workspace.pane.workersWithoutPane.title")}>
			<button
				type="button"
				data-pane-workers-chip=""
				aria-label={needText ? `${workersText} · ${needText}` : workersText}
				className="-ml-1.5 flex h-[22px] shrink-0 items-center gap-1.5 rounded-sm px-1.5 text-meta leading-4 whitespace-nowrap text-muted-foreground transition-colors duration-150 hover:bg-glass-tint-hover hover:text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
				onPointerDown={(event) => event.stopPropagation()}
				onClick={(event) => {
					event.stopPropagation();
					showWorkersInWorkView(leadKey);
				}}
			>
				{workersText}
				{needText && (
					<>
						<span aria-hidden="true">·</span>
						<span className="flex items-center gap-1 text-foreground">
							<ActivityDot activity="blocked" still decorative />
							{needText}
						</span>
					</>
				)}
			</button>
		</Titled>
	);
}

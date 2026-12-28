import { OverflowRevealText } from "@/components/ui/overflow-reveal-text";
import { Alert } from "@/components/ui/alert";
import { lazy, Suspense, useState } from "react";
import { AutomationEditor } from "@/components/automations/AutomationEditor";
import { AutomationListItem } from "@/components/automations/AutomationListItem";
import { ScheduleStatus } from "@/components/automations/ScheduleStatus";
import { useAutomations } from "@/components/automations/useAutomations";
import { PaneEmptyState } from "@/components/common/PaneEmptyState";
import { LoadingStatus } from "@/components/common/PanelStatus";
import { LoadingRow } from "@/components/common/StatusBlocks";
import { SectionHeaderRow } from "@/components/sidebar/SidebarItems";
import { RefreshButton } from "@/components/ui/refresh-button";
import { SidebarScrollArea } from "@/components/ui/scroll-area";
import type { AutomationSchedule } from "@/lib/automations/scheduleContract";
import { t, tAround } from "@/lib/i18n";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";

const GraphEditor = lazy(() =>
	import("@/components/automations/GraphEditor").then((module) => ({
		default: module.GraphEditor,
	})),
);

/** The open editor: a saved schedule or a saved graph. */
type AutomationEditing =
	| {
			kind: "schedule";
			schedule: AutomationSchedule;
			authority: DureBackendRouteAuthorityV1;
	  }
	| {
			kind: "graph";
			workflowId: string;
			authority: DureBackendRouteAuthorityV1;
	  };

/** What the pane is for and how a schedule is made, with the command kept
 * whole. */
function AutomationsIntro() {
	const [before, after] = tAround("automations.intro", "command");
	return (
		<>
			{before}
			<code className="whitespace-nowrap font-mono">dure schedule create</code>
			{after}
		</>
	);
}

export function AutomationsPane() {
	const {
		client,
		graphClient,
		graphs,
		graphError,
		snapshot,
		notes,
		loading,
		error,
		pro,
		refresh,
	} = useAutomations();
	const [editing, setEditing] = useState<AutomationEditing>();
	const count =
		(snapshot?.schedules.length ?? 0) + (graphs?.workflows.length ?? 0);
	return (
		<section
			className="flex min-h-0 min-w-0 flex-1 flex-col pt-1.5"
			aria-label={t("automations.title")}
		>
			<SectionHeaderRow
				as="h2"
				label={t("automations.title")}
				actions={
					<RefreshButton
						busy={loading}
						disabled={loading || !!editing}
						onClick={refresh}
					/>
				}
			/>
			{/* The empty pane is the house empty state (PaneEmptyState): the
			    notice and the intro sentence, which names how schedules are
			    made. The pane has no create action: its only one made graphs,
			    and graphs go (#2837). The first load centres its indicator in
			    the pane like every other tab; a refresh with a list on screen
			    shows on the header's refresh button instead of a row above the
			    list. */}
			{!snapshot && loading ? (
				<LoadingStatus className="min-h-0 flex-1" />
			) : !loading && !error && !graphError && snapshot && count === 0 ? (
				<PaneEmptyState
					role="status"
					compact
					title={t("automations.empty")}
					description={<AutomationsIntro />}
				/>
			) : (
			<SidebarScrollArea className="min-h-0 flex-1">
				<div className="space-y-3 px-3 py-3">
					<p className="text-xs leading-5 text-muted-foreground">
						<AutomationsIntro />
					</p>
					{snapshot && (
						<OverflowRevealText text={t("automations.runtime", { name: snapshot.authority.profileId })}
							className="text-[11px] text-muted-foreground" />
					)}
					{error && <Alert>{error}</Alert>}
					{graphError && <Alert>{graphError}</Alert>}
					{!!graphs?.workflows.length && (
						<p className="text-xs leading-5 text-muted-foreground">
							{t("automations.graph.retiring")}
						</p>
					)}
					{graphs?.workflows.map((workflow) => (
						<AutomationListItem
							key={workflow.workflowId}
							name={workflow.name}
							detail={t("automations.graph.stepCount", {
								count: workflow.nodeCount,
							})}
							status={t(
								workflow.enabled
									? "automations.graph.active"
									: workflow.activeVersion
										? "automations.paused"
										: "automations.graph.draft",
							)}
							disabled={loading || !!error || !!graphError}
							onOpen={() =>
								setEditing({
									kind: "graph",
									workflowId: workflow.workflowId,
									authority: graphs.authority,
								})
							}
						/>
					))}
					{snapshot?.schedules.map((schedule) => (
						<AutomationListItem
							key={schedule.scheduleId}
							name={schedule.name}
							detail={`${schedule.expression} · ${schedule.timezone}`}
							status={
								<ScheduleStatus
									schedule={schedule}
									profileId={snapshot.authority.profileId}
									note={notes.get(schedule.scheduleId)}
									row
								/>
							}
							disabled={loading || !!error}
							onOpen={() =>
								setEditing({
									kind: "schedule",
									schedule,
									authority: snapshot.authority,
								})
							}
						/>
					))}
					{snapshot && !snapshot.complete && (
						<p className="text-xs text-muted-foreground">
							{t("automations.limited")}
						</p>
					)}
				</div>
			</SidebarScrollArea>
			)}
			{editing?.kind === "schedule" && (
				<AutomationEditor
					client={client}
					authority={editing.authority}
					schedule={editing.schedule}
					note={notes.get(editing.schedule.scheduleId)}
					pro={pro}
					onSaved={refresh}
					onClose={() => setEditing(undefined)}
				/>
			)}
			{editing?.kind === "graph" && (
				<Suspense fallback={<LoadingRow>{t("common.loading")}</LoadingRow>}>
					<GraphEditor
						client={graphClient}
						scheduleClient={client}
						authority={editing.authority}
						workflowId={editing.workflowId}
						pro={pro}
						onSaved={refresh}
						onClose={() => setEditing(undefined)}
					/>
				</Suspense>
			)}
		</section>
	);
}

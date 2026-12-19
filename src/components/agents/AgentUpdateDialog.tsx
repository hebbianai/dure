import {
	useAgentUpdateRun,
	useInstalledDureVersion,
	useOlderAgents,
	useRestingRows,
} from "@/components/agents/useAgentUpdate";
import { Button } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogFooter,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { agentUpdateBackend } from "@/lib/agents/agentUpdateBackend";
import {
	type AgentUpdateRow,
	closeAgentUpdate,
	isAgentUpdateRunning,
	startAgentAgain,
	startAgentUpdate,
} from "@/lib/agents/agentUpdateRun";
import { agentUpdateRowText } from "@/lib/agents/agentUpdateText";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";

function AgentUpdateListRow({
	row,
	version,
}: {
	row: AgentUpdateRow;
	version: string;
}) {
	const failed = row.state.kind === "start_failed";
	return (
		<li
			className={cn(
				"flex items-center gap-2 rounded-lg",
				failed && "bg-destructive/10 pe-2",
			)}
		>
			{/* A row opens its agent: the run goes on behind it. The ring is
			    inset because the list scrolls and would cut one outside. */}
			<button
				type="button"
				className="min-w-0 flex-1 rounded-lg px-2 py-1.5 text-start outline-none transition-colors hover:bg-glass-tint-hover focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
				onClick={() => {
					closeAgentUpdate();
					revealAgent(row.agentId);
				}}
			>
				<span className="flex flex-wrap items-baseline gap-x-2">
					<span className="text-sm font-medium break-words text-foreground">
						{row.name}
					</span>
					<span className="text-xs text-muted-foreground tabular-nums">
						{row.fromVersion} → {version}
					</span>
				</span>
				<span
					className={cn(
						"mt-0.5 block text-xs break-words",
						failed ? "text-destructive" : "text-muted-foreground",
					)}
				>
					{agentUpdateRowText(row.state, {
						from: row.fromVersion,
						to: version,
					})}
				</span>
			</button>
			{failed ? (
				<Button
					type="button"
					size="sm"
					variant="destructive"
					className="shrink-0"
					onClick={() => void startAgentAgain(row.agentId)}
				>
					{t("agents.update.startAgain")}
				</Button>
			) : null}
		</li>
	);
}

/** The agents that run an older Dure, each with what holds it back, and the
 * one action that restarts them on the installed release one at a time.
 * Closing it leaves the run going. */
export function AgentUpdateDialog() {
	const run = useAgentUpdateRun();
	const version = useInstalledDureVersion();
	const older = useOlderAgents();
	const resting = useRestingRows(older);
	if (!run.dialogOpen || version === null) return null;
	const running = isAgentUpdateRunning(run);
	// Before a run, the list is who runs an older Dure now, each as its Host
	// reads; from the first run on, that run's agents and how each ended.
	const rows: readonly AgentUpdateRow[] =
		run.rows.length > 0 ? run.rows : resting;
	const waits = rows.some((row) => row.state.kind === "waiting");
	return (
		<Dialog open onOpenChange={(open) => !open && closeAgentUpdate()}>
			<DialogContent className="sm:max-w-lg">
				<DialogHeader>
					<DialogTitle>{t("agents.update.title")}</DialogTitle>
					<DialogDescription>
						{t("agents.update.line", { version })}
					</DialogDescription>
				</DialogHeader>
				{older.length === 0 && !running ? (
					<p role="status" className="text-sm text-foreground">
						{t("agents.update.allDone", { version })}
					</p>
				) : null}
				{rows.length > 0 ? (
					<ul
						aria-label={t("agents.update.title")}
						className="-mx-2 max-h-[min(28rem,55vh)] space-y-0.5 overflow-y-auto"
					>
						{rows.map((row) => (
							<AgentUpdateListRow
								key={row.agentId}
								row={row}
								version={version}
							/>
						))}
					</ul>
				) : null}
				{waits ? (
					<p className="text-xs text-muted-foreground">
						{t("agents.update.waitLine")}
					</p>
				) : null}
				<DialogFooter>
					{running || older.length === 0 ? (
						<Button type="button" variant="outline" onClick={closeAgentUpdate}>
							{t("common.close")}
						</Button>
					) : (
						<>
							<Button
								type="button"
								variant="outline"
								onClick={closeAgentUpdate}
							>
								{t("common.cancel")}
							</Button>
							<Button
								type="button"
								onClick={() => startAgentUpdate(older, agentUpdateBackend)}
							>
								{older.length === 1
									? t("agents.update.startOne")
									: t("agents.update.startMany", { count: older.length })}
							</Button>
						</>
					)}
				</DialogFooter>
			</DialogContent>
		</Dialog>
	);
}

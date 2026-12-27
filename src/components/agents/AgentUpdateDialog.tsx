import { useEffect, useId, useRef, useState } from "react";
import {
	useAgentUpdateAutomaticSwitch,
	useAgentUpdateRows,
	useAgentUpdateRun,
	useOlderAgents,
	useServerName,
	useUncheckedServers,
} from "@/components/agents/useAgentUpdate";
import {
	ServerSentence,
	UncheckedServers,
} from "@/components/agents/AgentUpdateServers";
import { Button } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogFooter,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { useFinishAgentRestart } from "@/components/agents/useFinishAgentRestart";
import type { Agent } from "@/types";
import { needsAnotherAccount } from "@/lib/agents/agentRuntimeRepair";
import {
	waitsForBackgroundWork,
	waitsForBackgroundWorkOrAsked,
} from "@/lib/agents/agentUpdate";
import { backendSupportsStopBackgroundWork } from "@/lib/agents/agentUpdateAutomatic";
import {
	agentBackgroundProcesses,
	agentUpdateBackend,
} from "@/lib/agents/agentUpdateBackend";
import {
	type AgentUpdateRow,
	askAgentsToFinish,
	closeAgentUpdate,
	goOnWithoutAgent,
	agentUpdateRowInHand,
	isAgentUpdateRunning,
	restartAgentOverBackgroundWork,
	startAgentAgain,
	startAgentUpdate,
	updateAgentNow,
} from "@/lib/agents/agentUpdateRun";
import {
	agentUpdateLeftProcesses,
	agentUpdateRowText,
	agentUpdateStatusText,
	stopBackgroundConfirmText,
} from "@/lib/agents/agentUpdateText";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { closeSettings, openSettingsPage } from "@/lib/settings/settingsBus";
import { Switch } from "@/components/ui/switch";
import { cn } from "@/lib/utils";
import type { BackgroundProcessV1 } from "../../../cli/lib/contracts/agent-runtime.mjs";

function AgentUpdateListRow({
	row,
	stoppedHere,
	canStopBackground,
}: {
	row: AgentUpdateRow & { restarting?: Agent };
	/** The run stopped at this agent. */
	stoppedHere: boolean;
	/** The agent waits only for background work and its backend supports an
	 * explicit restart over that background work. */
	canStopBackground: boolean;
}) {
	const restart = useFinishAgentRestart(row.restarting);
	const failed = row.state.kind === "start_failed";
	// Dure can't restart it at all, or its sign-in file stops every start:
	// Start again would do nothing.
	const startable =
		row.state.kind === "start_failed" &&
		row.state.cause !== "cannot_restart" &&
		!needsAnotherAccount(row.state.check);
	// Its scheduled tasks hold it: the person may restart it now, as a click
	// on Update agents does, and carry them over.
	const scheduled =
		row.state.kind === "waiting" && row.state.reason === "scheduled_tasks";
	// "Restart anyway" first reads which processes it stops, and then asks with
	// their names: the person agrees to that list and no other.
	const [stopBackground, setStopBackground] = useState<
		"reading" | { processes: readonly BackgroundProcessV1[] | null } | null
	>(null);
	const reading = useRef(0);
	const askStopBackground = async () => {
		const read = ++reading.current;
		setStopBackground("reading");
		const processes = await agentBackgroundProcesses(row.agentId);
		if (reading.current === read) setStopBackground({ processes });
	};
	const dropStopBackground = () => {
		reading.current += 1;
		setStopBackground(null);
	};
	const server = useServerName(row.hostId);
	const item = useRef<HTMLLIElement>(null);
	useEffect(() => {
		if (canStopBackground) return;
		reading.current += 1;
		setStopBackground(null);
	}, [canStopBackground]);
	// In a long list, the agent the run stopped at may be out of sight.
	useEffect(() => {
		if (stoppedHere) item.current?.scrollIntoView?.({ block: "nearest" });
	}, [stoppedHere]);
	const toConfirm =
		canStopBackground && stopBackground !== "reading" ? stopBackground : null;
	return (
		<li
			ref={item}
			className={cn(
				"rounded-lg",
				failed && "bg-destructive/10",
			)}
		>
			<div
				className={cn(
					"flex items-center gap-2",
					(restart?.action || startable || scheduled || (canStopBackground && !toConfirm)) &&
						"pe-2",
				)}
			>
				{/* A row opens its agent: the run goes on behind it. The ring is
				    inset because the list scrolls and would cut one outside. */}
				<button
					type="button"
					className="min-w-0 flex-1 rounded-lg px-2 py-1.5 text-start outline-none transition-colors hover:bg-glass-tint-hover focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
					onClick={() => {
						closeAgentUpdate();
						// Opened from Settings, the agent would open behind it.
						closeSettings();
						revealAgent(row.agentId);
					}}
				>
					<span className="flex flex-wrap items-baseline gap-x-2">
						<span className="text-sm font-medium break-words text-foreground">
							{row.name}
						</span>
						{/* On a server, the place comes first, on a line of its own
						    under the name. That line breaks after its "·", and
						    inside the name only when the name alone is wider than
						    the row. */}
						<span
							className={cn(
								"flex min-w-0 flex-wrap gap-x-1 text-xs text-muted-foreground",
								server !== undefined && "basis-full",
							)}
						>
							{server === undefined ? null : (
								<span className="min-w-0">
									<ServerSentence
										messageKey="agents.update.rowServer"
										server={server}
									/>{" "}
									·
								</span>
							)}
							<span className="whitespace-nowrap tabular-nums">
								{row.fromVersion} → {row.toVersion}
							</span>
						</span>
					</span>
					<span
						className={cn(
							"mt-0.5 block text-xs break-words",
							failed
								? "text-destructive"
								: agentUpdateLeftProcesses(row.state)
									? "text-status-warn"
									: "text-muted-foreground",
						)}
					>
						{restart?.text ?? agentUpdateRowText(row.state, {
							from: row.fromVersion,
							to: row.toVersion,
						})}
					</span>
				</button>
				{restart?.action ? (
					<Button
						type="button"
						size="sm"
						variant="outline"
						disabled={restart.busy}
						onClick={restart.finish}
					>
						{restart.action}
					</Button>
				) : startable ? (
					<Button
						type="button"
						size="sm"
						variant="destructive"
						className="shrink-0"
						onClick={() => startAgentAgain(row.agentId)}
					>
						{t("agents.update.startAgain")}
					</Button>
				) : null}
				{scheduled ? (
					<Button
						type="button"
						size="sm"
						variant="outline"
						className="shrink-0"
						onClick={() => updateAgentNow(row.agentId)}
					>
						{t("agents.update.updateNow")}
					</Button>
				) : null}
				{canStopBackground && !toConfirm ? (
					<Button
						type="button"
						size="sm"
						variant="outline"
						className="shrink-0"
						disabled={stopBackground === "reading"}
						onClick={() => void askStopBackground()}
					>
						{t("agents.update.restartAnyway")}
					</Button>
				) : null}
			</div>
			{canStopBackground && stopBackground === "reading" ? (
				<p role="status" className="px-2 pb-2 text-xs text-muted-foreground">
					{t("agents.update.stopProcessesReading")}
				</p>
			) : null}
			{toConfirm ? (
				<div className="flex flex-wrap items-center justify-between gap-2 px-2 pb-2">
					<span className="min-w-0 text-xs break-words text-status-warn">
						{stopBackgroundConfirmText(toConfirm.processes)}
					</span>
					<div className="flex items-center gap-1.5">
						<Button
							type="button"
							size="xs"
							variant="destructive"
							onClick={() => {
								dropStopBackground();
								restartAgentOverBackgroundWork(
									row,
									agentUpdateBackend,
									toConfirm.processes ?? [],
								);
							}}
						>
							{t("agents.update.stopAndUpdate")}
						</Button>
						<Button
							type="button"
							size="xs"
							variant="ghost"
							onClick={dropStopBackground}
						>
							{t("common.cancel")}
						</Button>
					</div>
				</div>
			) : null}
		</li>
	);
}

/** "Update agents after each update", the switch Settings has, as one line
 * under the list. */
function AgentUpdateAutomaticLine() {
	const automatic = useAgentUpdateAutomaticSwitch();
	const id = useId();
	return (
		<div className="flex items-start gap-2">
			<Switch
				id={id}
				size="sm"
				className="mt-0.5"
				checked={automatic.checked}
				disabled={automatic.disabled}
				onCheckedChange={automatic.onCheckedChange}
			/>
			<label htmlFor={id} className="text-xs text-muted-foreground">
				{t("agents.update.auto.title")}
				{automatic.unsupported ? (
					<span className="block">{t("agents.update.auto.needsBackend")}</span>
				) : null}
			</label>
		</div>
	);
}

/** The agents that run an older Dure, each with what holds it back, and the
 * one action that restarts them on the installed release one at a time.
 * Closing it leaves the run going. */
export function AgentUpdateDialog() {
	const run = useAgentUpdateRun();
	const older = useOlderAgents(true);
	const unchecked = useUncheckedServers();
	const rows = useAgentUpdateRows(run, older);
	const profiles = useBackendCompatibilityStore((state) => state.profiles);
	if (!run.dialogOpen) return null;
	const running = isAgentUpdateRunning(run);
	// Agents the run doesn't have, as beside one a pane handed over.
	const held = rows.filter((row) => row.restarting);
	const restarting = new Set(held.map((row) => row.agentId));
	const outside = older.filter(
		(candidate) => !restarting.has(candidate.agentId) && !agentUpdateRowInHand(candidate.agentId, run),
	);
	const stopped =
		rows.find((row) => row.agentId === run.stoppedAt)?.state.kind ===
		"start_failed";
	// Agents only their background work holds, not asked yet to end it. While
	// the run stops at an agent it would not restart them.
	const askable =
		run.stoppedAt === null
			? rows.filter((row) => waitsForBackgroundWork(row.state))
			: [];
	// Waiting agents are updated when they rest, but not while the run stops.
	const waits =
		run.stoppedAt === null && rows.some((row) => !row.restarting && row.state.kind === "waiting");

	return (
		<Dialog open onOpenChange={(open) => !open && closeAgentUpdate()}>
			<DialogContent className="sm:max-w-lg">
				<DialogHeader>
					<DialogTitle>{t("agents.update.title")}</DialogTitle>
					<DialogDescription role="status">
						{agentUpdateStatusText(run, running, older.length ? older : held)}
					</DialogDescription>
					{/* A server whose agents aren't listed: Settings › Backends
					    says why. */}
					{unchecked.length > 0 ? (
						<div className="flex flex-wrap items-center gap-x-3 gap-y-1">
							<p className="text-sm text-muted-foreground">
								<UncheckedServers names={unchecked} />
							</p>
							<Button
								type="button"
								size="sm"
								variant="outline"
								onClick={() => {
									closeAgentUpdate();
									openSettingsPage("backends");
								}}
							>
								{t("agents.update.show")}
							</Button>
						</div>
					) : null}
				</DialogHeader>
				{rows.length > 0 ? (
					<ul
						aria-label={t("agents.update.title")}
						className="-mx-2 max-h-[min(28rem,55vh)] space-y-0.5 overflow-y-auto"
					>
						{rows.map((row) => (
							<AgentUpdateListRow
								key={row.agentId}
								row={row}
								stoppedHere={row.agentId === run.stoppedAt}
								canStopBackground={
									run.stoppedAt === null &&
									waitsForBackgroundWorkOrAsked(row.state) &&
									backendSupportsStopBackgroundWork(row.profileId, profiles)
								}
							/>
						))}
					</ul>
				) : null}
				{waits ? (
					<p className="text-xs text-muted-foreground">
						{t("agents.update.waitLine")}
					</p>
				) : null}
				<AgentUpdateAutomaticLine />
				<DialogFooter>
					{stopped ? (
						<Button type="button" variant="outline" onClick={goOnWithoutAgent}>
							{t("agents.update.goOn")}
						</Button>
					) : null}
					<Button type="button" variant="outline" onClick={closeAgentUpdate}>
						{outside.length === 0 ? t("common.close") : t("common.cancel")}
					</Button>
					{askable.length > 0 ? (
						<Button
							type="button"
							variant="outline"
							onClick={() => askAgentsToFinish(askable, agentUpdateBackend)}
						>
							{askable.length === 1
								? t("agents.update.askOne")
								: t("agents.update.askMany", { count: askable.length })}
						</Button>
					) : null}
					{outside.length > 0 ? (
						<Button
							type="button"
							onClick={() => startAgentUpdate(outside, agentUpdateBackend)}
						>
							{outside.length === 1
								? t("agents.update.startOne")
								: t("agents.update.startMany", { count: outside.length })}
						</Button>
					) : null}
				</DialogFooter>
			</DialogContent>
		</Dialog>
	);
}

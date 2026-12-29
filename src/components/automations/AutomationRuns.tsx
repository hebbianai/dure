import { useEffect, useState } from "react";
import { ScheduleAccounts } from "@/components/automations/ScheduleStatus";
import { Alert } from "@/components/ui/alert";
import { SafeMarkdown } from "@/components/common/SafeMarkdown";
import { EmptyHint, LoadingRow } from "@/components/common/StatusBlocks";
import { RefreshButton } from "@/components/ui/refresh-button";
import { observeRunHistory } from "@/lib/automations/observeRunHistory";
import {
	foldSkippedRuns,
	occurrenceStatus,
	type ScheduleOccurrence,
	saysWhyNotStarted,
	scheduleErrorMessage,
	withoutReport,
} from "@/lib/automations/scheduleContract";
import { type ScheduleNote, turnsOff } from "@/lib/automations/scheduleNotes";
import { t } from "@/lib/i18n";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import type { ScheduleClient } from "@/lib/ipc/dureSchedule";
import { cn } from "@/lib/utils";

export function AutomationRuns({
	client,
	authority,
	scheduleId,
	providerId,
	projectId,
	initialSelection,
	agentGoneStep,
	note,
}: {
	client: ScheduleClient;
	authority: DureBackendRouteAuthorityV1;
	scheduleId: string;
	providerId?: string;
	projectId?: string;
	initialSelection?: string;
	/** What the person does next, while the schedule is off because its
	 * agent was ended or removed: said under the run that turned it off. */
	agentGoneStep?: string;
	/** What turned the schedule off, where one of its runs did. Runs opens on
	 * that run: later ones, such as the prompts merged into one that still
	 * waited, are listed above it. */
	note?: ScheduleNote;
}) {
	const turnedOff =
		note?.kind === "not_trusted" || note?.kind === "agent_gone" ? note.kind : undefined;
	const [runs, setRuns] = useState<ScheduleOccurrence[]>([]);
	const [selected, setSelected] = useState(initialSelection);
	const [report, setReport] =
		useState<Awaited<ReturnType<ScheduleClient["inspect"]>>>();
	const [error, setError] = useState<string>();
	const [loading, setLoading] = useState(true);
	const [refresh, setRefresh] = useState(0);
	useEffect(() => {
		setReport(undefined);
		return observeRunHistory({
			list: () => client.occurrences(scheduleId, authority),
			select: (runs) =>
				selected ??
				(turnedOff && runs.find((run) => turnsOff(run) === turnedOff))
					?.idempotencyKey ??
				runs[0]?.idempotencyKey,
			inspect: (key) => client.inspect(key, authority),
			onList: setRuns,
			onResult: (_runs, next) => {
				setReport(next);
				setError(undefined);
			},
			onError: (reason) => setError(scheduleErrorMessage(reason)),
			onLoading: setLoading,
		});
	}, [client, authority, scheduleId, selected, turnedOff, refresh]);
	const missing =
		report?.resultMarkdown === null
			? withoutReport(report.occurrence)
			: undefined;
	const step =
		report && turnsOff(report.occurrence) === "agent_gone"
			? agentGoneStep
			: undefined;
	return (
		<section
			className="grid min-h-[340px] min-w-0 gap-0 wrap-anywhere md:grid-cols-[230px_minmax(0,1fr)]"
			aria-label={t("automations.runs")}
		>
			<div className="min-w-0 border-b border-border p-3 md:border-r md:border-b-0">
				<div className="mb-2 flex items-center justify-between gap-2">
					<h3 className="text-xs font-medium">{t("automations.recentRuns")}</h3>
					<RefreshButton
						busy={loading}
						disabled={loading}
						onClick={() => setRefresh((value) => value + 1)}
					/>
				</div>
				{loading && runs.length === 0 && (
					<LoadingRow>{t("common.loading")}</LoadingRow>
				)}
				{!loading && !error && runs.length === 0 && (
					<EmptyHint>{t("automations.noRuns")}</EmptyHint>
				)}
				<div className="max-h-[360px] space-y-1 overflow-y-auto">
					{foldSkippedRuns(runs).map((line) => {
						const [run] = line;
						const shown = line.some((each) => each.idempotencyKey === report?.occurrence.idempotencyKey);
						return (
							<button
								type="button"
								key={run.idempotencyKey}
								aria-pressed={shown}
								className={cn(
									"w-full rounded-lg p-2 text-left text-xs hover:bg-muted",
									shown && "bg-muted",
								)}
								onClick={() => setSelected(run.idempotencyKey)}
							>
								<span className="block">
									{new Date(run.createdAtMs).toLocaleString()}
								</span>
								<span className="mt-1 block text-[11px] text-muted-foreground">
									{t(
										run.trigger.kind === "manual"
											? "automations.manual"
											: "automations.scheduled",
									)}{" "}
									· {occurrenceStatus(run)}
									{line.length > 1 && <> · {t("automations.skippedRuns", { count: line.length })}</>}
								</span>
							</button>
						);
					})}
				</div>
				{runs.length === 128 && (
					<p className="mt-2 text-xs text-muted-foreground">
						{t("automations.limited")}
					</p>
				)}
			</div>
			<div className="min-w-0 space-y-4 bg-background p-5">
				{error && <Alert>{error}</Alert>}
				{report && (
					<>
						<div className="space-y-1">
							<h3 className="text-sm font-medium">
								{occurrenceStatus(report.occurrence)}
							</h3>
							{!report.occurrence.run?.completed &&
								(note?.kind !== "automatic" || note.reason !== report.occurrence.blockedReason) && (
									<ScheduleAccounts
										reason={report.occurrence.blockedReason}
										profileId={authority.profileId}
										providerId={report.occurrence.runtime?.session?.providerId ?? providerId}
										projectId={projectId}
									/>
								)}
							<p className="text-xs text-muted-foreground">
								{t("automations.runRevision", {
									revision: report.occurrence.scheduleRevision,
								})}
							</p>
						</div>
						{report.occurrence.errorCode && !saysWhyNotStarted(report.occurrence) && (
							<Alert>{report.occurrence.errorCode}</Alert>
						)}
						{report.resultMarkdown !== null && (
							<SafeMarkdown markdown={report.resultMarkdown} />
						)}
						{(missing ?? step) && (
							<p className="text-xs leading-6 text-muted-foreground">
								{missing ?? step}
							</p>
						)}
						{(report.occurrence.run || report.occurrence.runtime?.session) && (
							<dl className="grid min-w-0 gap-1 border-t border-border pt-3 text-[11px] text-muted-foreground">
								{report.occurrence.runtime?.session && (
									<>
										<dt>{t("automations.session")}</dt>
										<dd className="break-all font-mono" data-selectable>
											{report.occurrence.runtime.session.sessionId}
										</dd>
									</>
								)}
								<dt>{t("automations.workspace")}</dt>
								<dd className="break-all font-mono" data-selectable>
									{report.occurrence.runtime?.session?.workspaceId ??
										report.occurrence.run?.workspaceId}
								</dd>
							</dl>
						)}
					</>
				)}
			</div>
		</section>
	);
}

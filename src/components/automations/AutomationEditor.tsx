import { Clock3, Pause, Play, X } from "lucide-react";
import { Alert } from "@/components/ui/alert";
import { useEffect, useState } from "react";
import {
	AutomationFlow,
	type AutomationStep,
} from "@/components/automations/AutomationFlow";
import { AutomationRuns } from "@/components/automations/AutomationRuns";
import { ScheduleAccounts, ScheduleStatus } from "@/components/automations/ScheduleStatus";
import { useScheduleAgent } from "@/components/automations/useScheduleAgent";
import {
	readScheduleInteractionPreference,
	useAutomationAction,
} from "@/components/automations/useAutomations";
import { FormField } from "@/components/common/FormField";
import { LoadingRow} from "@/components/common/StatusBlocks";
import { Button, ConfirmationButton } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogTitle,
} from "@/components/ui/dialog";
import { IconButton } from "@/components/ui/icon-button";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { Input } from "@/components/ui/input";
import { providerShutdownMessage } from "@/lib/agents/startStepFailure";
import { Segmented } from "@/components/ui/segmented";
import {
	type AutomationSchedule,
	isScheduleDraftValid,
	scheduleDraft,
	scheduleErrorMessage,
	withScheduleInteractionPreference,
} from "@/lib/automations/scheduleContract";
import { t } from "@/lib/i18n";
import { automaticPause, type ScheduleNote } from "@/lib/automations/scheduleNotes";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import type {
	ScheduleClient,
	ScheduleProject,
	SchedulePutIntent,
} from "@/lib/ipc/dureSchedule";
import { useUnsentText } from "@/lib/ui/unsentText";

/** What the person does about a schedule its agent's end turned off, by how
 * that agent stands in this app. One that runs again needs no step. */
const AGENT_GONE_STEP = {
	resumable: "automations.agentPrompt.resumeAgent",
	ended: "automations.agentPrompt.replace",
	unlisted: "automations.agentPrompt.replace",
} as const;

export function AutomationEditor({
	client,
	authority,
	schedule,
	note,
	pro,
	onSaved,
	onClose,
}: {
	client: ScheduleClient;
	authority: DureBackendRouteAuthorityV1;
	schedule: AutomationSchedule;
	/** What its row says beside whether it is on. */
	note?: ScheduleNote;
	pro: boolean;
	onSaved: () => void;
	onClose: () => void;
}) {
	const [saved, setSaved] = useState(schedule);
	const [draft, setDraft] = useState(() => scheduleDraft(schedule));
	const [step, setStep] = useState<AutomationStep>("trigger");
	const [tab, setTab] = useState<"flow" | "runs">(pro ? "flow" : "runs");
	// Only the agents a schedule starts start in a project.
	const startsAgents = schedule.runTemplate !== undefined;
	const [projects, setProjects] = useState<ScheduleProject[]>([]);
	const [projectError, setProjectError] = useState<string>();
	const [projectsLimited, setProjectsLimited] = useState(false);
	const [projectsLoading, setProjectsLoading] = useState(startsAgents);
	const [testRunKey, setTestRunKey] = useState<string>();
	const [confirmClose, setConfirmClose] = useState(false);
	const action = useAutomationAction();
	const agent = useScheduleAgent(
		saved.agentPrompt?.agentId,
		authority.profileId,
	);
	// The note is of the schedule as the list read it. An edit while it is
	// paused leaves the pause as it was.
	const asRead =
		saved.revision === schedule.revision ||
		(saved.autoPause !== undefined && saved.autoPause.atMs === schedule.autoPause?.atMs);
	const standing =
		note && asRead && (!saved.enabled || note.kind === "waits")
			? note
			: automaticPause(saved);
	// How its agent stands while the schedule is off for that agent's end.
	const gone =
		standing?.kind === "agent_gone" && agent.state !== "runs"
			? agent.state
			: undefined;
	// An agent this app saw end takes no prompt until it runs again, so Run
	// and Resume schedule wait for that. One this app doesn't list may run on
	// its backend: those stay offered, and a refusal says why.
	const goneReason =
		gone && gone !== "unlisted"
			? t("automations.pausedAgentGone", { name: agent.name ?? "" })
			: undefined;
	const shutdown = providerShutdownMessage(saved.runTemplate?.providerId);
	const dirty = JSON.stringify(draft) !== JSON.stringify(scheduleDraft(saved));
	useUnsentText(dirty);
	const locked = action.busy || action.retryable;
	const valid = isScheduleDraftValid(draft);
	useEffect(() => {
		if (!startsAgents) return;
		let current = true;
		void client
			.projects(authority)
			.then((value) => {
				if (!current) return;
				setProjects(value.projects);
				setProjectsLimited(!value.complete);
			})
			.catch((reason: unknown) => {
				if (current) setProjectError(scheduleErrorMessage(reason));
			})
			.finally(() => {
				if (current) setProjectsLoading(false);
			});
		return () => {
			current = false;
		};
	}, [client, authority, startsAgents]);

	function persist(nextDraft = draft) {
		const intent: SchedulePutIntent = {
			...structuredClone(
				withScheduleInteractionPreference(
					nextDraft,
					readScheduleInteractionPreference(),
				),
			),
			schemaVersion: 1,
			scheduleId: saved.scheduleId,
			expectedRevision: saved.revision,
			idempotencyKey: `schedule-put-${crypto.randomUUID()}`,
		};
		void action.perform(async () => {
			const next = await client.put(intent, authority);
			// A put receipt can omit progress. A paused edit keeps the original
			// pause in the store, and switching on clears it.
			setSaved(
				!saved.enabled && !next.enabled && saved.autoPause && !next.autoPause
					? { ...next, autoPause: saved.autoPause }
					: next,
			);
			setDraft(scheduleDraft(next));
			onSaved();
		});
	}
	function run() {
		if (!pro || dirty) return;
		const key = `schedule-run-${crypto.randomUUID()}`;
		void action.perform(async () => {
			const occurrence = await client.runOnce(saved, key, authority);
			setTestRunKey(occurrence.idempotencyKey);
			setTab("runs");
		});
	}
	function close() {
		if (action.busy) return;
		if (dirty || action.retryable) setConfirmClose(true);
		else onClose();
	}

	return (
		<Dialog
			open
			onOpenChange={(open) => {
				if (!open) close();
			}}
		>
			<DialogContent
				className="flex max-h-[calc(100dvh-3rem)] w-[calc(100%-2rem)] flex-col gap-0 overflow-hidden p-0 sm:max-w-[960px]"
				showCloseButton={false}
				dismiss="escape-only"
			>
				<header className="flex shrink-0 items-start justify-between gap-4 border-b border-border px-5 py-4">
					<div className="min-w-0 space-y-1">
						<DialogTitle className="truncate text-base">
							{saved.name}
						</DialogTitle>
						<DialogDescription className="text-xs">
							{t("automations.runtime", { name: authority.profileId })}
						</DialogDescription>
					</div>
					<IconButton
						title={t("common.close")}
						showTooltip={false}
						disabled={action.busy}
						onClick={close}
					>
						<X />
					</IconButton>
				</header>
				<div className="flex shrink-0 flex-wrap items-center justify-between gap-3 border-b border-border px-5 py-3">
					<Segmented
						value={tab}
						onChange={setTab}
						variant="pills"
						size="sm"
						options={[
							{ value: "flow", label: t("automations.flow") },
							{ value: "runs", label: t("automations.runs") },
						]}
					/>
					<span className="min-w-0 text-xs text-muted-foreground sm:text-right">
						<ScheduleStatus
							schedule={saved}
							profileId={authority.profileId}
							note={standing}
						/>
						{standing?.kind === "automatic" && (
							<ScheduleAccounts
								reason={standing.reason}
								profileId={authority.profileId}
								providerId={saved.runTemplate?.providerId}
								projectId={saved.runTemplate?.projectId}
							/>
						)}
					</span>
				</div>
				<div className="min-h-0 overflow-y-auto">
					{tab === "flow" && (
						<>
							<div className="border-b border-border px-5 py-4">
								<FormField label={t("automations.name")}>
									<Input
										value={draft.name}
										disabled={!pro || locked}
										onChange={(event) =>
											setDraft({ ...draft, name: event.target.value })
										}
									/>
								</FormField>
							</div>
							{projectsLoading && (
								<LoadingRow className="px-5 pt-3">
									{t("common.loading")}
								</LoadingRow>
							)}
							{projectError && (
								<Alert className="mx-5 mt-3">{projectError}</Alert>
							)}
							{projectsLimited && (
								<p className="px-5 pt-3 text-xs text-muted-foreground">
									{t("automations.limited")}
								</p>
							)}
							<AutomationFlow
								draft={draft}
								profileId={authority.profileId}
								step={step}
								setStep={setStep}
								setDraft={setDraft}
								disabled={!pro || locked}
								projects={projects}
							/>
						</>
					)}
					{tab === "runs" && (
						<AutomationRuns
							key={testRunKey ?? saved.scheduleId}
							client={client}
							authority={authority}
							scheduleId={saved.scheduleId}
							providerId={saved.runTemplate?.providerId}
							projectId={saved.runTemplate?.projectId}
							initialSelection={testRunKey}
							agentGoneStep={
								gone && t(AGENT_GONE_STEP[gone], { name: agent.name ?? "" })
							}
							note={standing}
						/>
					)}
				</div>
				<footer className="shrink-0 space-y-3 border-t border-border px-5 py-4">
					{action.error && (
						<Alert>
							<div className="space-y-2">
								<p>{action.error}</p>
								{action.retryable && (
									<>
										<p>{t("automations.retryHelp")}</p>
										<Button
											size="xs"
											variant="outline"
											disabled={action.busy}
											onClick={() => {
												void action.perform();
											}}
										>
											{t("common.retry")}
										</Button>
									</>
								)}
							</div>
						</Alert>
					)}
					{action.busy && <LoadingRow>{t("common.loading")}</LoadingRow>}
					{confirmClose ? (
						<InlineConfirmRow
							className="flex-wrap [&>span]:basis-full [&>span]:whitespace-normal"
							question={t(
								action.retryable
									? "automations.closeUncertain"
									: "automations.discardQuestion",
							)}
							confirmLabel={t("common.close")}
							onCancel={() => setConfirmClose(false)}
							onConfirm={onClose}
						/>
					) : (
						<div className="flex flex-wrap items-center gap-2">
							<Button
								size="sm"
								variant="outline"
								disabled={locked || dirty || goneReason !== undefined || (!saved.enabled && !!shutdown)}
								title={saved.enabled ? goneReason : shutdown ?? goneReason}
								onClick={() =>
									persist({ ...scheduleDraft(saved), enabled: !saved.enabled })
								}
							>
								{saved.enabled ? <Pause /> : <Clock3 />}
								{t(saved.enabled ? "automations.pause" : "automations.resume")}
							</Button>
							<div className="ml-auto flex items-center gap-2">
								{pro && !shutdown && (
									<Button
										size="sm"
										variant="outline"
										disabled={dirty || locked || goneReason !== undefined}
										title={goneReason ?? t("automations.saveFirst")}
										onClick={run}
									>
										<Play />
										{t("automations.testRun")}
									</Button>
								)}
								{pro && (
									<ConfirmationButton
										disabled={!valid || locked || !dirty}
										onClick={() => persist()}
									>
										{t("common.save")}
									</ConfirmationButton>
								)}
							</div>
						</div>
					)}
				</footer>
			</DialogContent>
		</Dialog>
	);
}

import { useLaunchPermissions } from "@/components/settings/useProviderLaunchDefaultsProjection";
import { ArrowRight, Bot, Clock3, FileText } from "lucide-react";
import { useScheduleAgent } from "@/components/automations/useScheduleAgent";
import { FormField } from "@/components/common/FormField";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { SelectField, SelectOption } from "@/components/ui/select-field";
import { Textarea } from "@/components/ui/textarea";
import { providerAsksBeforeCommands, supportsNativeBypass, commandApprovalHint } from "@/lib/agents/providerPermissions";
import { PROVIDERS } from "@/lib/agents/providerCatalog";
import { providerShutdownMessage } from "@/lib/agents/startStepFailure";
import {
	type AgentPromptDraft,
	SCHEDULE_PROVIDERS,
	type ScheduleDraft,
} from "@/lib/automations/scheduleContract";
import { t } from "@/lib/i18n";
import type { ScheduleProject } from "@/lib/ipc/dureSchedule";

export type AutomationStep = "trigger" | "agent" | "result";

/** The words of the flow that depend on what the schedule does when it is
 * due: it starts an agent, or sends its prompt to one that exists. */
const WORDS = {
	starts: {
		scope: "automations.flowScope",
		runtimeHelp: "automations.runtimeHelp",
		result: "automations.retainedReport",
		resultHelp: "automations.resultHelp",
	},
	sends: {
		scope: "automations.agentPrompt.flowScope",
		runtimeHelp: "automations.agentPrompt.runtimeHelp",
		result: "automations.agentPrompt.result",
		resultHelp: "automations.agentPrompt.resultHelp",
	},
} as const;

/** The Agent step of a schedule that sends its prompt to an agent that
 * exists: which agent, and the prompt. */
function SentPromptFields({
	draft,
	agentName,
	setDraft,
}: {
	draft: AgentPromptDraft;
	agentName: string | undefined;
	setDraft: (draft: ScheduleDraft) => void;
}) {
	return (
		<>
			{/* A fact, not a field: another agent takes another schedule. */}
			<dl className="grid gap-2 text-xs">
				<dt className="leading-none font-medium">
					{t("automations.agentPrompt.agent")}
				</dt>
				<dd className="text-muted-foreground">{agentName}</dd>
			</dl>
			<FormField label={t("automations.agentPrompt.prompt")}>
				<Textarea
					holdsUnsent={false}
					className="min-h-32 text-xs"
					value={draft.agentPrompt.prompt}
					onChange={(event) =>
						setDraft({
							...draft,
							agentPrompt: { ...draft.agentPrompt, prompt: event.target.value },
						})
					}
				/>
			</FormField>
			<p className="text-xs leading-5 text-muted-foreground">
				{t("automations.agentPrompt.help")}
			</p>
		</>
	);
}

export function AutomationFlow({
	draft,
	profileId,
	step,
	setStep,
	setDraft,
	disabled,
	projects,
}: {
	draft: ScheduleDraft;
	/** The backend that keeps the schedule. */
	profileId: string;
	step: AutomationStep;
	setStep: (step: AutomationStep) => void;
	setDraft: (draft: ScheduleDraft) => void;
	disabled: boolean;
	projects: ScheduleProject[];
}) {
	const provider = draft.runTemplate?.providerId;
	const permissions = useLaunchPermissions(profileId, provider);
	const inheritsBypass = permissions.inheritsBypass && provider && supportsNativeBypass(provider);
	const mode = draft.runTemplate?.permissionMode;
	const skips = mode === "skip_permissions" || (mode === undefined && inheritsBypass);
	const approvalHint = provider && !skips ? commandApprovalHint(provider, permissions.supported) : undefined;
	const shutdown = providerShutdownMessage(draft.runTemplate?.providerId);
	const { name: agentName } = useScheduleAgent(
		draft.agentPrompt?.agentId,
		profileId,
	);
	const words = WORDS[draft.agentPrompt ? "sends" : "starts"];
	const steps = [
		{ id: "trigger", icon: Clock3, detail: draft.expression },
		{
			id: "agent",
			icon: Bot,
			detail: agentName ?? draft.runTemplate?.providerId,
		},
		{ id: "result", icon: FileText, detail: t(words.result) },
	] as const;
	return (
		<div className="grid min-h-0 min-w-0 gap-0 md:grid-cols-[minmax(0,1fr)_300px]">
			<div className="flex min-w-0 flex-col justify-center gap-8 bg-muted/20 px-5 py-10 md:py-16">
				<ol
					className="flex min-w-0 flex-wrap items-center justify-center gap-2"
					aria-label={t("automations.flow")}
				>
					{steps.map(({ id, icon: Icon, detail }, index) => (
						<li key={id} className="flex min-w-0 items-center gap-2">
							{index > 0 && (
								<ArrowRight
									className="size-4 text-muted-foreground"
									aria-hidden="true"
								/>
							)}
							<Button
								variant={step === id ? "outline" : "ghost"}
								className="h-auto w-[116px] flex-col items-start gap-3 rounded-xl border border-border bg-background px-3 py-4 text-left shadow-xs"
								aria-pressed={step === id}
								onClick={() => setStep(id)}
							>
								<Icon className="size-5 text-muted-foreground" />
								<span className="text-xs font-medium">
									{t(`automations.${id}`)}
								</span>
								<span className="block w-full truncate text-[10px] font-normal text-muted-foreground">
									{detail}
								</span>
							</Button>
						</li>
					))}
				</ol>
				<p className="mx-auto max-w-80 text-center text-xs leading-5 text-muted-foreground">
					{t(words.scope)}
				</p>
			</div>
			<div className="min-w-0 border-t border-border p-5 md:border-t-0 md:border-l">
				<h3 className="mb-4 text-sm font-medium">{t(`automations.${step}`)}</h3>
				<fieldset disabled={disabled} className="grid min-w-0 gap-4">
					{step === "trigger" && (
						<>
							<FormField
								label={t("automations.expression")}
								description={t("automations.cronHelp")}
							>
								<Input
									value={draft.expression}
									onChange={(event) =>
										setDraft({ ...draft, expression: event.target.value })
									}
									className="font-mono text-xs"
								/>
							</FormField>
							<FormField label={t("automations.timezone")}>
								<Input
									value={draft.timezone}
									onChange={(event) =>
										setDraft({ ...draft, timezone: event.target.value })
									}
								/>
							</FormField>
							<FormField label={t("automations.activation")}>
								<SelectField
									value={draft.enabled ? "active" : "paused"}
									onValueChange={(nextValue) =>
										setDraft({
											...draft,
											enabled: nextValue === "active",
										})
									}
								>
									<SelectOption value="paused">
										{t("automations.paused")}
									</SelectOption>
									<SelectOption value="active">
										{t("automations.active")}
									</SelectOption>
								</SelectField>
							</FormField>
							<p className="text-xs leading-5 text-muted-foreground">
								{t(words.runtimeHelp)}
							</p>
						</>
					)}
					{step === "agent" && draft.agentPrompt && (
						<SentPromptFields
							draft={draft}
							agentName={agentName}
							setDraft={setDraft}
						/>
					)}
					{step === "agent" && draft.runTemplate && (
						<>
							<FormField
								label={t("automations.project")}
								description={
									projects.length === 0
										? t("automations.noProjects")
										: undefined
								}
							>
								<SelectField
									value={draft.runTemplate.projectId}
									onValueChange={(nextValue) =>
										setDraft({
											...draft,
											runTemplate: {
												...draft.runTemplate,
												projectId: nextValue,
											},
										})
									}
								>
									<SelectOption value="">
										{t("automations.chooseProject")}
									</SelectOption>
									{draft.runTemplate.projectId &&
										!projects.some(
											(project) => project.id === draft.runTemplate.projectId,
										) && (
											<SelectOption value={draft.runTemplate.projectId}>
												{draft.runTemplate.projectId}
											</SelectOption>
										)}
									{projects.map((project) => (
										<SelectOption key={project.id} value={project.id}>
											{project.displayName}
										</SelectOption>
									))}
								</SelectField>
							</FormField>
							<FormField label={t("automations.provider")}>
								<SelectField
									value={draft.runTemplate.providerId}
									display={shutdown}
									disabled={
										disabled ||
										(!shutdown && draft.runTemplate.executionProfile?.kind === "credential_reference")
									}
									onValueChange={(nextValue) =>
										setDraft({
											...draft,
											runTemplate: {
												...draft.runTemplate,
												providerId: nextValue,
												...(shutdown && { executionProfile: { kind: "provider_default" as const } }),
												permissionMode:
													draft.runTemplate.permissionMode === "skip_permissions" &&
													!supportsNativeBypass(nextValue)
														? "default"
														: draft.runTemplate.permissionMode,
												model: undefined,
												effort: undefined,
											},
										})
									}
								>
									{!shutdown && !SCHEDULE_PROVIDERS.some((id) => id === draft.runTemplate.providerId) && (
										<SelectOption value={draft.runTemplate.providerId}>
											{draft.runTemplate.providerId}
										</SelectOption>
									)}
									{SCHEDULE_PROVIDERS.map((id) => (
										<SelectOption key={id} value={id}>
											{PROVIDERS[id].label}
										</SelectOption>
									))}
								</SelectField>
							</FormField>
							{(["model", "effort"] as const).map((field) => (
								<FormField key={field} label={t(`automations.${field}`)}>
									<Input
										value={draft.runTemplate[field] ?? ""}
										placeholder={t("automations.providerDefault")}
										onChange={(event) =>
											setDraft({
												...draft,
												runTemplate: {
													...draft.runTemplate,
													[field]: event.target.value.trim() || undefined,
												},
											})
										}
									/>
								</FormField>
							))}
							<FormField label={t("automations.prompt")}>
								<Textarea
									holdsUnsent={false}
									className="min-h-32 text-xs"
									value={draft.runTemplate.prompt}
									onChange={(event) =>
										setDraft({
											...draft,
											runTemplate: {
												...draft.runTemplate,
												prompt: event.target.value,
											},
										})
									}
								/>
							</FormField>
							<FormField label={t("automations.permissions")} description={approvalHint}>
								<SelectField
									value={draft.runTemplate.permissionMode ?? "inherit"}
									onValueChange={(nextValue) =>
										setDraft({
											...draft,
											runTemplate: {
												...draft.runTemplate,
												permissionMode:
													nextValue === "inherit"
														? undefined
														: nextValue === "skip_permissions"
															? "skip_permissions"
															: "default",
											},
										})
									}
								>
									<SelectOption value="inherit">
										{t("automations.defaultPermissions")}
										{inheritsBypass && ` · ${t("agents.chat.permissionSkip")}`}
									</SelectOption>
									<SelectOption value="default">
										{providerAsksBeforeCommands(draft.runTemplate.providerId, permissions.supported)
											? t("automations.requireApprovals")
											: t("agents.chat.permissionDefault")}
									</SelectOption>
									{(draft.runTemplate.permissionMode === "skip_permissions" || supportsNativeBypass(draft.runTemplate.providerId)) && (
										<SelectOption value="skip_permissions">
											{t("automations.skipPermissions")}
										</SelectOption>
									)}
								</SelectField>
							</FormField>
							<FormField label={t("automations.workspace")}>
								<SelectField
									value={draft.runTemplate.worktree?.kind ?? "dedicated"}
									onValueChange={(kind) => {
										if (
											kind === (draft.runTemplate.worktree?.kind ?? "dedicated")
										)
											return;
										setDraft({
											...draft,
											runTemplate: {
												...draft.runTemplate,
												worktree:
													kind === "project_root"
														? { kind: "project_root" }
														: undefined,
											},
										});
									}}
								>
									<SelectOption value="dedicated">
										{t("automations.isolatedWorktree")}
									</SelectOption>
									<SelectOption value="project_root">
										{t("automations.noWorktree")}
									</SelectOption>
								</SelectField>
							</FormField>
							<p className="text-xs leading-5 text-muted-foreground">
								{t(
									draft.runTemplate.worktree?.kind === "project_root"
										? "automations.noWorktreeHelp"
										: "automations.worktreeHelp",
								)}
							</p>
						</>
					)}
					{step === "result" && (
						<p className="text-xs leading-6 text-muted-foreground">
							{t(words.resultHelp)}
						</p>
					)}
				</fieldset>
			</div>
		</div>
	);
}

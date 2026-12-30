import { AgentLoadFacts, Fact } from "./WorkSideFacts";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { Clock3 } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { WorkAccount } from "@/components/work/WorkAccount";
import { WorkKeptProviderMove } from "@/components/work/WorkKeptProviderMove";
import { AgentRenameDialog } from "@/components/agents/AgentRenameDialog";
import {
	CustomModelDialog,
	CustomModelMenuFooter,
	ENTER_MODEL_VALUE,
	SIGN_IN_VALUE,
	SignInMenuFooter,
} from "@/components/agents/CustomModelDialog";
import {
	CHECK_FOR_UPDATES_VALUE,
	ModelRuntimeFooter,
} from "@/components/agents/ModelRuntimeFooter";
import { useAgentRelations } from "@/components/agents/useAgentRelations";
import {
	useAgentRowTitles,
} from "@/components/agents/useAgentRowFacts";
import { useAgentTitle } from "@/components/agents/useAgentTitle";
import { useOlderAgents } from "@/components/agents/useAgentUpdate";
import { useFinishAgentRestart } from "@/components/agents/useFinishAgentRestart";
import { useSignInDialog } from "@/components/agents/useSignInDialog";
import { resumeFromWork, workResumeLabel } from "@/components/work/useWorkResume";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { ScrollArea } from "@/components/ui/scroll-area";
import { SelectField, SelectOption } from "@/components/ui/select-field";
import {
	useWorkSideAboutLaunch,
	useWorkSideAboutSummary,
	useWorkSideAgentRunState,
	useWorkSideRunsOn,
	useWorkSideStop,
} from "@/components/work/useWorkSideAbout";
import {
	AmbiguousAgentRuntimeTargetError,
} from "@/lib/agents/agentBackendProfile";
import { openAgentUpdate } from "@/lib/agents/agentUpdateRun";
import { credentialSwitchFailureClause } from "@/lib/agents/credentialSwitchFailureDescription";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { providerCatalogSignIn } from "@/lib/agents/providerSignIn";
import { t } from "@/lib/i18n";
import type {
	AboutComputerChoice,
	AboutLaunchField,
} from "@/lib/work/workSideAbout";
import {
	sessionStartFailureReason,
	terminalRecoveryFailure,
	terminalRecoveryFailureMessageId,
} from "@/lib/terminal/terminalRecoveryFailure";
import { isMainWindow } from "@/lib/workspace/window/windows";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import { type Agent, PROVIDERS } from "@/types";

type PendingComputerChoice =
	| {
			readonly kind: "launch";
			readonly choices: readonly AboutComputerChoice[];
	  }
	| {
			readonly kind: "field";
			readonly field: "model" | "effort";
			readonly value: string | null;
			readonly choices: readonly AboutComputerChoice[];
	  }
	| {
			readonly kind: "stop";
			readonly choices: readonly AboutComputerChoice[];
	  };

/** The About tab of a conversation's right side (#2651): one-line task summary
 * when known, what Dure knows of the agent (Model, Effort, Account editable
 * directly through the backend without needing an open pane), and what the
 * person can do with it (Rename, Show in Space, Stop/Resume). A fact Dure
 * doesn't know has no row. */
export function WorkSideAbout({ agent }: { agent: Agent }) {
	const [renaming, setRenaming] = useState(false);
	const [customModelOpen, setCustomModelOpen] = useState(false);
	const signInDialog = useSignInDialog();
	const [confirmingStop, setConfirmingStop] = useState(false);
	const [selectedBackendProfileId, setSelectedBackendProfileId] = useState<
		string | undefined
	>(undefined);
	const [pendingChoice, setPendingChoice] =
		useState<PendingComputerChoice | null>(null);
	const [stopping, setStopping] = useState(false);
	const [resuming, setResuming] = useState(false);
	const [stoppedLocally, setStoppedLocally] = useState(false);
	const [actionError, setActionError] = useState<string | null>(null);

	const agentTitle = useAgentTitle(agent) ?? agent.name;
	const summary = useWorkSideAboutSummary(agent);
	const launch = useWorkSideAboutLaunch(agent, selectedBackendProfileId);
	const runsOn = useWorkSideRunsOn(agent);
	const worksFor = useWorksFor(agent.id);
	const restart = useFinishAgentRestart(agent);
	const runState = useWorkSideAgentRunState(agent);
	const stopAgent = useWorkSideStop(agent);
	// "Update agents" runs in the main window, and opens its list there.
	const older = useOlderAgents();
	const updatable =
		isMainWindow() && older.some((entry) => entry.agentId === agent.id);

	// Reset transient action state when switching to another agent (including
	// two hosts whose agents share the same ID).
	useEffect(() => {
		void agent.id;
		void agent.sessionId;
		setCustomModelOpen(false);
		setConfirmingStop(false);
		setSelectedBackendProfileId(undefined);
		setPendingChoice(null);
		setStopping(false);
		setResuming(false);
		setStoppedLocally(false);
		setActionError(null);
	}, [agent.id, agent.sessionId]);

	// Once the runtime becomes ended in store, drop the local optimistic flag.
	useEffect(() => {
		if (runState === "ended") setStoppedLocally(false);
	}, [runState]);

	const isStopped = runState === "ended" || stoppedLocally;

	const handleOpenLaunchField = () => {
		if (launch.computerChoices) {
			setConfirmingStop(false);
			setActionError(null);
			setPendingChoice({ kind: "launch", choices: launch.computerChoices });
			return;
		}
		if (launch.duplicateTarget) {
			setConfirmingStop(false);
			setPendingChoice(null);
			setActionError(t("work.side.about.duplicateTarget"));
			return;
		}
		launch.onOpenCatalog();
	};

	const selectLaunchField = async (
		field: "model" | "effort",
		value: string | null,
		overrideBackendProfileId?: string,
	) => {
		setActionError(null);
		const outcome = await launch.onSelectField(
			field,
			value,
			overrideBackendProfileId,
		);
		if (outcome.kind === "choose_computer") {
			setConfirmingStop(false);
			setPendingChoice({
				kind: "field",
				field,
				value,
				choices: outcome.choices,
			});
			return;
		}
		setPendingChoice(null);
	};

	const executeStop = async (overrideBackendProfileId?: string) => {
		if (stopping) return;
		setStopping(true);
		setActionError(null);
		try {
			const outcome = await stopAgent(
				overrideBackendProfileId ?? selectedBackendProfileId,
			);
			setConfirmingStop(false);
			if (outcome.kind === "choose_computer") {
				setPendingChoice({ kind: "stop", choices: outcome.choices });
				return;
			}
			setPendingChoice(null);
			setStoppedLocally(true);
		} catch (error) {
			setConfirmingStop(false);
			setPendingChoice(null);
			setActionError(
				error instanceof AmbiguousAgentRuntimeTargetError
					? t("work.side.about.duplicateTarget")
					: error instanceof Error && error.message.trim()
						? error.message
						: t("work.side.about.stopFailed"),
			);
		} finally {
			setStopping(false);
		}
	};

	const onChooseComputer = (backendProfileId: string) => {
		const choice = pendingChoice;
		if (!choice) return;
		setPendingChoice(null);
		setSelectedBackendProfileId(backendProfileId);
		if (choice.kind === "launch") return;
		if (choice.kind === "field") {
			void selectLaunchField(choice.field, choice.value, backendProfileId);
			return;
		}
		void executeStop(backendProfileId);
	};

	const onStopClick = () => {
		if (runState === "working") {
			setConfirmingStop(true);
			return;
		}
		void executeStop();
	};

	const onResumeClick = async () => {
		if (resuming) return;
		setResuming(true);
		setActionError(null);
		try {
			await resumeFromWork(agent);
			setStoppedLocally(false);
		} catch (error) {
			const failure = terminalRecoveryFailure("resume", error);
			setActionError(
				failure.busy || failure.heldElsewhere
					? t(terminalRecoveryFailureMessageId(failure, false))
					: sessionStartFailureReason(failure.detail.trim()) || t("work.side.about.resumeFailed"),
			);
		} finally {
			setResuming(false);
		}
	};

	const errorMessage = actionError ?? launch.error;
	const providerLabel = PROVIDERS[agent.provider].label;
	const openCatalogSignIn = () => {
		void signInDialog.open(
			providerCatalogSignIn(agent.provider, launch.signInAccount?.id, () => {
				launch.onOpenCatalog();
			}),
		);
	};

	return (
		<ScrollArea className="min-h-0 flex-1">
			<div data-slot="work-side-about" className="flex flex-col gap-5 px-5 py-4">
				{summary && (
					<p className="m-0 text-xs leading-5 text-foreground [overflow-wrap:anywhere]">
						{summary}
					</p>
				)}
				<dl className="m-0 flex flex-col text-xs">
					<Fact label={t("work.side.about.agent")}>
						{PROVIDERS[agent.provider].label}
					</Fact>
					{launch.facts.model && (
						<Fact label={t("agents.chat.modelLabel")}>
							<LaunchFactValue
								label={t("agents.chat.modelLabel")}
								providerLabel={providerLabel}
								field={launch.facts.model}
								ended={launch.kept?.error !== undefined}
								promptInsteadOfMenu={
									Boolean(launch.computerChoices) || launch.duplicateTarget
								}
								onOpenCatalog={handleOpenLaunchField}
								onSelect={(value) => {
									if (value === CHECK_FOR_UPDATES_VALUE) {
										launch.onCheckUpdates();
										return;
									}
									if (value === ENTER_MODEL_VALUE) {
										setCustomModelOpen(true);
										return;
									}
									if (value === SIGN_IN_VALUE) {
										openCatalogSignIn();
										return;
									}
									void selectLaunchField("model", value);
								}}
							/>
						</Fact>
					)}
					{launch.facts.effort && (
						<Fact label={t("agents.chat.effortLabel")}>
							<LaunchFactValue
								label={t("agents.chat.effortLabel")}
								field={launch.facts.effort}
								ended={launch.kept?.error !== undefined}
								promptInsteadOfMenu={
									Boolean(launch.computerChoices) || launch.duplicateTarget
								}
								onOpenCatalog={handleOpenLaunchField}
								onSelect={(value) => {
									void selectLaunchField("effort", value);
								}}
							/>
						</Fact>
					)}
					<Fact label={t("work.side.about.account")}>
						<WorkAccount agent={agent} model={launch.currentModel} />
					</Fact>
					<WorkKeptProviderMove agent={agent} />
					{launch.kept && (
						<KeptChange
							failure={launch.kept.error}
							busy={launch.keptBusy}
							// Its failure takes the place of another act's older one.
							onApplyNow={() => {
								setActionError(null);
								launch.onApplyKept();
							}}
							onCancel={() => {
								setActionError(null);
								launch.onCancelKept();
							}}
						/>
					)}
					<div aria-hidden="true" className="my-2.5 h-px bg-glass-hairline" />
					<Fact label={t("work.side.about.runsOn")}>{runsOn}</Fact>
					{agent.branch && (
						<Fact label={t("spaces.pane.branch")}>{agent.branch}</Fact>
					)}
					<AgentLoadFacts
						profile={agentManagerBackendProfileId(agent)}
						agentId={agent.id}
						terminal={agentSessionWindowTarget(agent)?.kind === "terminal"}
					/>
					{worksFor && (
						<Fact label={t("work.side.about.worksFor")}>{worksFor}</Fact>
					)}
				</dl>
				<div className="flex flex-col gap-2">
					{pendingChoice ? (
						<div
							role="alertdialog"
							aria-label={t("work.side.about.chooseComputerQuestion", {
								name: agentTitle,
							})}
							className="flex flex-col gap-2 rounded-md border border-glass-hairline bg-glass-tint px-3 py-2.5 text-xs"
							onKeyDown={(event) => {
								if (event.key === "Escape") {
									event.stopPropagation();
									setPendingChoice(null);
								}
							}}
						>
							<p className="m-0 leading-5 text-foreground">
								{t("work.side.about.chooseComputerQuestion", {
									name: agentTitle,
								})}
							</p>
							<div className="flex flex-wrap gap-1.5">
								{pendingChoice.choices.map((choice) => (
									<Button
										key={choice.backendProfileId}
										type="button"
										variant="outline"
										size="sm"
										disabled={stopping}
										onClick={() => onChooseComputer(choice.backendProfileId)}
									>
										{choice.label}
									</Button>
								))}
								<Button
									type="button"
									variant="ghost"
									size="sm"
									disabled={stopping}
									onClick={() => setPendingChoice(null)}
								>
									{t("common.cancel")}
								</Button>
							</div>
						</div>
					) : confirmingStop ? (
						<InlineConfirmRow
							wholeQuestion
							question={t("work.side.about.stopWorkingQuestion", {
								name: agentTitle,
							})}
							confirmLabel={t("work.side.about.stop")}
							cancelLabel={t("common.cancel")}
							busy={stopping}
							onConfirm={() => void executeStop()}
							onCancel={() => setConfirmingStop(false)}
						/>
					) : (
						<div className="flex flex-wrap gap-2">
							{restart && (
								<span role="status" className="basis-full text-xs text-muted-foreground">
									{restart.text}
								</span>
							)}
							<Button
								type="button"
								variant="outline"
								size="sm"
								onClick={() => setRenaming(true)}
							>
								{t("common.agentRename.tooltip")}
							</Button>
							<Button
								type="button"
								variant="outline"
								size="sm"
								onClick={() => revealAgent(agent.id)}
							>
								{t("work.detail.showInSpace")}
							</Button>
							{isStopped && !restart ? (
								<Button
									type="button"
									variant="outline"
									size="sm"
									disabled={resuming}
									aria-busy={resuming}
									onClick={() => void onResumeClick()}
								>
									{workResumeLabel(agent)}
								</Button>
							) : (
								<Button
									type="button"
									variant="outline"
									size="sm"
									disabled={stopping}
									aria-busy={stopping}
									onClick={onStopClick}
								>
									{t("work.side.about.stop")}
								</Button>
							)}
							{/* After Stop, so that it never appears under a press meant for Stop. */}
							{restart?.action && (
								<Button type="button" variant="outline" size="sm" onClick={restart.finish} disabled={restart.busy}>
									{restart.action}
								</Button>
							)}
							{updatable && (
								<Button
									type="button"
									variant="outline"
									size="sm"
									onClick={openAgentUpdate}
								>
									{t("agents.update.open")}
								</Button>
							)}
						</div>
					)}
					{errorMessage && (
						<ErrorText title={actionError ? undefined : launch.errorTitle}>
							{errorMessage}
						</ErrorText>
					)}
				</div>
			</div>
			<AgentRenameDialog
				agent={agent}
				open={renaming}
				onOpenChange={setRenaming}
			/>
			<CustomModelDialog
				open={customModelOpen}
				providerLabel={providerLabel}
				value={launch.facts.model?.checkedValue ?? ""}
				onOpenChange={setCustomModelOpen}
				onSave={(value) => {
					void selectLaunchField("model", value);
				}}
			/>
			{signInDialog.dialog}
		</ScrollArea>
	);
}

function LaunchFactValue({
	label,
	providerLabel,
	field,
	ended = false,
	promptInsteadOfMenu = false,
	onOpenCatalog,
	onSelect,
}: {
	label: string;
	providerLabel?: string;
	field: AboutLaunchField;
	/** The kept choice the row shows ended without applying: it still names
	 * the choice, and no longer says that it waits. */
	ended?: boolean;
	promptInsteadOfMenu?: boolean;
	onOpenCatalog: () => void;
	onSelect: (value: string | null) => void;
}) {
	const [menuOpen, setMenuOpen] = useState(false);
	if (!field.editable) {
		return <span>{field.display}</span>;
	}
	const waits = field.kept && !ended;
	return (
		<SelectField
			variant="value"
			aria-label={label}
			title={
				waits
					? t("agents.runtime.settingsPending")
					: `${label}: ${field.display}`
			}
			className={waits ? "text-status-warn" : undefined}
			value={field.checkedValue ?? ""}
			display={field.display}
			disabled={field.busy}
			open={promptInsteadOfMenu ? false : menuOpen}
			onOpenChange={(open) => {
				if (promptInsteadOfMenu) {
					if (open) onOpenCatalog();
					return;
				}
				setMenuOpen(open);
				if (open) onOpenCatalog();
			}}
			onValueChange={(next) => onSelect(next || null)}
		>
			{field.status && (
				<p role="status" className="px-2 py-1 text-xs text-muted-foreground">
					{field.status}
				</p>
			)}
			{field.options.map((option) => (
				<SelectOption
					key={
						option.value === null
							? "selection:null"
							: `selection:${option.value}`
					}
					value={option.value ?? ""}
					disabled={option.unavailableReason !== undefined}
					description={option.unavailableReason}
				>
					{option.label}
				</SelectOption>
			))}
			{field.footerNote !== undefined && (
				<ModelRuntimeFooter note={field.footerNote} />
			)}
			{field.allowCustomModel && <CustomModelMenuFooter />}
			{field.allowSignIn && providerLabel !== undefined && (
				<SignInMenuFooter providerLabel={providerLabel} />
			)}
		</SelectField>
	);
}

/** The change kept for a working agent, under the rows it changes. While it
 * waits: when it applies, and the one Cancel for all of it. Once it ended
 * without applying: why, and the pane's two acts for it. The words are the
 * pane's for the same change. */
function KeptChange({
	failure,
	busy,
	onApplyNow,
	onCancel,
}: {
	failure?: string;
	/** An act on it runs: none of them takes another click. */
	busy: boolean;
	onApplyNow: () => void;
	onCancel: () => void;
}) {
	if (failure) {
		return (
			<div
				data-slot="work-side-about-kept"
				className="flex flex-col items-start gap-1.5 py-1"
			>
				<ErrorText title={failure}>
					{t("agents.runtime.pendingSettingsFailed", {
						error: credentialSwitchFailureClause(failure),
					})}
				</ErrorText>
				<div className="flex flex-wrap gap-1.5">
					<Button
						type="button"
						variant="outline"
						size="xs"
						disabled={busy}
						// What interrupting costs, in the words the pane's menu
						// has above the same act.
						title={t("agents.runtime.discardSourceDescription")}
						onClick={onApplyNow}
					>
						{t("agents.runtime.applySettingsNow")}
					</Button>
					<Button
						type="button"
						variant="outline"
						size="xs"
						disabled={busy}
						onClick={onCancel}
					>
						{t("agents.runtime.keepCurrentSettings")}
					</Button>
				</div>
			</div>
		);
	}
	return (
		<div
			data-slot="work-side-about-kept"
			className="flex min-h-8 flex-wrap items-center justify-end gap-x-2 py-1 text-right"
		>
			<p
				role="status"
				className="m-0 flex items-center gap-1 text-xs text-muted-foreground"
			>
				<Clock3
					aria-hidden="true"
					className="size-3 shrink-0 text-status-warn"
				/>
				{t("agents.runtime.settingsPending")}
			</p>
			<Button
				type="button"
				variant="outline"
				size="xs"
				aria-label={t("agents.runtime.cancelPendingSettings")}
				disabled={busy}
				onClick={onCancel}
			>
				{t("common.cancel")}
			</Button>
		</div>
	);
}

/** The agent that manages this one, by the title its rows show. */
function useWorksFor(agentId: string): string | undefined {
	const manager = useAgentRelations().managerOf(agentId);
	const keys = useMemo(
		() => (manager === undefined ? [] : [manager]),
		[manager],
	);
	return useAgentRowTitles(keys)[0];
}

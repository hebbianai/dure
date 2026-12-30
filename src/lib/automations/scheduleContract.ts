import { accountKeptText } from "@/lib/agents/accountKeep";
import { ACTIVE_PROVIDER_IDS, PROVIDERS, scheduledShutdownProvider } from "@/lib/agents/providerCatalog";
import { providerShutdownMessage } from "@/lib/agents/startStepFailure";
import {
	type AgentExecutionProfileV1,
	parseAgentExecutionProfileV1,
} from "@/lib/agents/chat/agentConversationContract";
import { t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { FOLDER_TRUST_DECLINED } from "@/lib/ipc/dureFolderQuestions";
import { asRecord } from "@/lib/payloadGuards";
import {
	isProviderEffortSelection,
	isProviderModelSelection,
} from "../../../cli/lib/contracts/provider-launch-selection.mjs";
import {
	isScheduleRuntime,
	schedulePromptWait,
	scheduleRuntimeStatus,
	type ScheduleRuntime,
} from "../../../cli/lib/contracts/schedule-runtime.mjs";

interface ScheduleTemplate {
	projectId: string;
	providerId: string;
	prompt: string;
	model?: string;
	effort?: string;
	permissionMode?: "default" | "skip_permissions";
	executionProfile?: AgentExecutionProfileV1;
	worktree?:
		| { kind: "project_root" }
		| { kind: "dedicated"; baseCommitSha?: string };
	/** Recorded from Default agent pane when saved in the app. Absent follows
	 * the backend default: chat where the provider supports it. */
	interactionPreference?: "native_cli";
}

/** The prompt a schedule sends to an agent that exists (#3508). */
interface ScheduleAgentPrompt {
	agentId: string;
	prompt: string;
}

/** What a schedule does when it is due: it starts an agent from a template,
 * or sends a prompt to one that exists. It has exactly one, as its backend
 * keeps it. */
type ScheduleTarget =
	| { runTemplate: ScheduleTemplate; agentPrompt?: undefined }
	| { agentPrompt: ScheduleAgentPrompt; runTemplate?: undefined };

interface ScheduleFacts {
	schemaVersion: 1;
	scheduleId: string;
	revision: number;
	name: string;
	enabled: boolean;
	expression: string;
	timezone: string;
	createdAtMs: number;
	updatedAtMs: number;
	autoPause?: { reason: string; atMs: number };
	pausedByRemoval?: boolean;
	deletedAtMs?: number;
}

export type AutomationSchedule = ScheduleFacts & ScheduleTarget;

export type ScheduleDraft = Pick<
	ScheduleFacts,
	"name" | "enabled" | "expression" | "timezone"
> &
	ScheduleTarget;

/** The draft of a schedule that sends its prompt to an agent that exists. */
export type AgentPromptDraft = Extract<
	ScheduleDraft,
	{ agentPrompt: ScheduleAgentPrompt }
>;

export interface ScheduleOccurrence {
	accountKeep?: { account: string; keptFor: string[] };
	blockedReason?: string;
	runtime?: ScheduleRuntime;
	schemaVersion: 2;
	scheduleId: string;
	scheduleRevision: number;
	trigger: { kind: "manual" } | { kind: "scheduled"; scheduledForMs: number };
	idempotencyKey: string;
	launchState: "pending" | "started" | "failed";
	run?: {
		runId: string;
		taskId: string;
		dispatchId: string;
		generation: number;
		workspaceId: string;
		completed: boolean;
		blockedBy?: string;
	};
	/** The agent a prompt was for, where the schedule sends one to an agent
	 * that exists. Such a run starts no agent: `operationId` is the prompt's
	 * own, and it has no report. */
	agentId?: string;
	operationId?: string;
	errorCode?: string;
	createdAtMs: number;
	updatedAtMs: number;
}

export function scheduleContractError(): never {
	throw new DureBackendRequestError(
		"schedule_response_invalid",
		t("automations.invalidResponse"),
		{ kind: "contract" },
	);
}

function text(value: unknown): value is string {
	return typeof value === "string" && value.length > 0;
}

function integer(value: unknown, minimum = 0): value is number {
	return (
		typeof value === "number" && Number.isSafeInteger(value) && value >= minimum
	);
}

function validTemplate(value: unknown): boolean {
	const template = asRecord(value);
	const worktree =
		template?.worktree === undefined ? undefined : asRecord(template.worktree);
	return !(
		!template ||
		!text(template.projectId) ||
		!text(template.providerId) ||
		!text(template.prompt) ||
		(template.model !== undefined &&
			!isProviderModelSelection(template.model)) ||
		(template.effort !== undefined &&
			!isProviderEffortSelection(template.effort)) ||
		(template.permissionMode !== undefined &&
			!["default", "skip_permissions"].includes(
				String(template.permissionMode),
			)) ||
		(template.executionProfile !== undefined &&
			!parseAgentExecutionProfileV1(template.executionProfile)) ||
		(template.interactionPreference !== undefined &&
			template.interactionPreference !== "native_cli") ||
		(template.worktree !== undefined &&
			!(
				worktree?.kind === "project_root" && Object.keys(worktree).length === 1
			) &&
			!(
				worktree?.kind === "dedicated" &&
				Object.keys(worktree).every((key) =>
					["kind", "baseCommitSha"].includes(key),
				) &&
				(worktree.baseCommitSha === undefined ||
					(typeof worktree.baseCommitSha === "string" &&
						/^(?:[a-fA-F0-9]{40}|[a-fA-F0-9]{64})$/.test(
							worktree.baseCommitSha,
						)))
			))
	);
}

function validAgentPrompt(value: unknown): boolean {
	const sent = asRecord(value);
	return !!sent && text(sent.agentId) && text(sent.prompt);
}

// Newer backends may name a reason this version does not know yet.
function validReason(value: unknown): boolean {
	return typeof value === "string" && /^[a-z_]{1,64}$/.test(value);
}

export function parseSchedule(value: unknown): AutomationSchedule {
	const record = asRecord(value);
	if (
		record?.schemaVersion !== 1 ||
		!text(record.scheduleId) ||
		!integer(record.revision, 1) ||
		!text(record.name) ||
		typeof record.enabled !== "boolean" ||
		!text(record.expression) ||
		!text(record.timezone) ||
		!integer(record.createdAtMs) ||
		!integer(record.updatedAtMs) ||
		(record.deletedAtMs !== undefined && !integer(record.deletedAtMs)) ||
		!(record.agentPrompt === undefined
			? validTemplate(record.runTemplate)
			: record.runTemplate === undefined && validAgentPrompt(record.agentPrompt))
	)
		scheduleContractError();
	// An unreadable optional observation must not hide the whole schedule list.
	let normalized = record;
	if (normalized.autoPause !== undefined) {
		const pause = asRecord(normalized.autoPause);
		if (
			normalized.enabled ||
			!pause ||
			!validReason(pause.reason) ||
			!integer(pause.atMs) ||
			pause.atMs > 8.64e15
		) {
			const { autoPause: _invalid, ...rest } = normalized;
			normalized = rest;
		}
	}
	if (
		normalized.pausedByRemoval !== undefined &&
		(normalized.pausedByRemoval !== true ||
			normalized.enabled ||
			normalized.autoPause !== undefined)
	) {
		const { pausedByRemoval: _invalid, ...rest } = normalized;
		normalized = rest;
	}
	// Preserve optional execution identity and worktree fields on every edit.
	return normalized as unknown as AutomationSchedule;
}

export function parseOccurrence(value: unknown): ScheduleOccurrence {
	const record = asRecord(value);
	const keep = asRecord(record?.accountKeep);
	const trigger = asRecord(record?.trigger);
	const run = record?.run === undefined ? undefined : asRecord(record.run);
	if (
		record?.schemaVersion !== 2 ||
		!text(record.scheduleId) ||
		!integer(record.scheduleRevision, 1) ||
		!text(record.idempotencyKey) ||
		!integer(record.createdAtMs) ||
		!integer(record.updatedAtMs) ||
		(record.runtime !== undefined && !isScheduleRuntime(record.runtime)) ||
		!trigger ||
		!(
			trigger.kind === "manual" ||
			(trigger.kind === "scheduled" && integer(trigger.scheduledForMs))
		) ||
		!["pending", "started", "failed"].includes(String(record.launchState)) ||
		(record.agentId !== undefined && !text(record.agentId)) ||
		(record.operationId !== undefined && !text(record.operationId)) ||
		(record.accountKeep !== undefined &&
			(!text(keep?.account) ||
				!Array.isArray(keep?.keptFor) ||
				!keep.keptFor.length ||
				!keep.keptFor.every(text))) ||
		(record.errorCode !== undefined && !text(record.errorCode)) ||
		(record.launchState === "started" &&
			(!text(record.operationId) || record.errorCode !== undefined)) ||
		(record.launchState === "failed" && !text(record.errorCode)) ||
		(record.launchState === "pending" && record.errorCode !== undefined) ||
		(record.run !== undefined &&
			(!run ||
				!text(run.runId) ||
				!text(run.taskId) ||
				!text(run.dispatchId) ||
				!integer(run.generation, 1) ||
				!text(run.workspaceId) ||
				typeof run.completed !== "boolean" ||
				(run.blockedBy !== undefined && !text(run.blockedBy))))
	)
		scheduleContractError();
	if (
		record.blockedReason !== undefined &&
		(record.agentId !== undefined || !validReason(record.blockedReason))
	) {
		const { blockedReason: _invalid, ...occurrence } = record;
		return occurrence as unknown as ScheduleOccurrence;
	}
	return record as unknown as ScheduleOccurrence;
}

/** Why a run was skipped: an earlier one waited for the person's answer. */
const SKIPPED_FOR_FOLDER = "schedule_skipped_folder_question";

const START_FAILURES: Record<string, string> = {
	model_selection_unsupported: "agents.startFailure.modelUnsupported",
	antigravity_first_setup_open: "ipc.dureRun.antigravitySchedule",
	schedule_claude_project_trust_required: "automations.projectTrustRequired",
	[FOLDER_TRUST_DECLINED]: "automations.folderNotTrusted",
	[SKIPPED_FOR_FOLDER]: "automations.folderSkipped",
};

/** The agent a prompt was for was ended or removed. The run that says so, or
 * [`AGENT_NOT_FOUND`], turned its schedule off. */
export const AGENT_ENDED = "schedule_agent_ended";
/** The backend has no agent to send the prompt to. */
export const AGENT_NOT_FOUND = "schedule_agent_not_found";

/** Why a prompt for an agent that exists did not have a confirmed delivery. */
const PROMPT_FAILURES: Record<string, string> = {
	agent_conversation_turn_unconfirmed: "ipc.agentConversation.deliveryUnconfirmed",
	schedule_prompt_merged: "automations.agentPrompt.merged",
	schedule_prompt_withdrawn: "automations.agentPrompt.withdrawn",
	schedule_prompt_outdated: "automations.agentPrompt.outdated",
	[AGENT_ENDED]: "automations.agentPrompt.agentEnded",
	[AGENT_NOT_FOUND]: "automations.agentPrompt.agentNotFound",
};

/** Why such a prompt waits, as its agent stands now. */
const PROMPT_WAITS: Record<string, string> = {
	providerWorking: "automations.agentPrompt.waits.working",
	inputRequired: "automations.agentPrompt.waits.question",
	approvalRequired: "automations.agentPrompt.waits.approval",
	signedOut: "automations.agentPrompt.waits.signedOut",
	providerError: "automations.agentPrompt.waits.stopped",
	turnFailed: "automations.agentPrompt.waits.stopped",
	asleep: "automations.agentPrompt.waits.asleep",
	antigravitySetup: "ipc.dureRun.antigravitySchedule",
	loginAtLimit: "automations.agentPrompt.waits.loginAtLimit",
	couldNotStart: "automations.agentPrompt.waits.couldNotStart",
	providerStarting: "automations.agentPrompt.waits.starting",
	exitedWithoutReport: "automations.agentPrompt.waits.sessionEnded",
};

/** Where a prompt for an agent that exists stands: it starts no agent. */
function promptStatus({ launchState, errorCode, runtime }: ScheduleOccurrence): string {
	if (launchState === "started") return t("automations.agentPrompt.sent");
	if (launchState === "failed")
		return t(PROMPT_FAILURES[errorCode ?? ""] ?? "automations.agentPrompt.notSent");
	return t(PROMPT_WAITS[schedulePromptWait(runtime) ?? ""] ?? "automations.agentPrompt.waiting");
}

/** Whether the run's status already says in words why it didn't start, or
 * why its prompt was not sent. */
export function saysWhyNotStarted({
	accountKeep,
	launchState,
	errorCode,
	agentId,
	blockedReason,
}: ScheduleOccurrence): boolean {
	if (launchState !== "failed" || !errorCode) return false;
	if (
		accountKeep ||
		providerShutdownMessage(scheduledShutdownProvider(errorCode))
	)
		return true;
	const said = agentId === undefined ? START_FAILURES : PROMPT_FAILURES;
	if (typeof said[errorCode] === "string") return true;
	// A previous folder hold does not explain a failure after it was released.
	return (
		blockedReason !== undefined &&
		blockedReason !== "start_failed" &&
		blockedReason !== "folder_trust" &&
		BLOCKED.has(blockedReason)
	);
}

/** What a run that has no report shows in its place. One that failed says
 * why in its status. */
export function withoutReport(occurrence: ScheduleOccurrence): string | undefined {
	const { launchState, agentId, blockedReason, run } = occurrence;
	if (launchState === "failed") return undefined;
	if (agentId === undefined) {
		const ended =
			launchState === "started" && blockedReason && !run?.blockedBy && !goesOn(occurrence);
		return t(ended ? "automations.stoppedBeforeReport" : "automations.noReport");
	}
	return t(
		launchState === "started"
			? "automations.agentPrompt.answersThere"
			: "automations.agentPrompt.waitsHelp",
	);
}

// The three runs can have different blockers. The pause names the last one.
const BLOCKED: ReadonlyMap<string, { run: string; last: string }> = new Map([
	["no_turn", { run: "automations.blocked.noTurn", last: "noTurn" }],
	["sign_in", { run: "automations.blocked.signIn", last: "signIn" }],
	["usage_limit", { run: "work.conversations.failed.usageLimit", last: "usageLimit" }],
	["question", { run: "automations.blocked.question", last: "question" }],
	["folder_trust", { run: "automations.blocked.folderTrust", last: "folderTrust" }],
	["project_accounts", { run: "automations.blocked.projectAccounts", last: "projectAccounts" }],
	["start_failed", { run: "automations.startFailed", last: "startFailed" }],
]);

/** Why Dure paused a schedule, in the editor's full sentences. */
export function automaticPauseText(
	reason: string,
	time: string,
	context?: { readonly account?: string; readonly project?: string },
): string {
	const last = BLOCKED.get(reason)?.last;
	const detail =
		reason === "project_accounts"
			? t("automations.autoPause.projectAccounts", {
					account: context?.account ?? t("common.default"),
					project: context?.project ?? t("automations.project"),
				})
			: last
				? t(`automations.autoPause.${last}`)
				: "";
	return t("automations.autoPause", { time, last: detail }).trimEnd();
}

/** The last blocker in a few words, for a schedule's row. */
export function lastBlocker(reason: string): string | undefined {
	const last = BLOCKED.get(reason)?.last;
	return last && t(`automations.autoPause.row.${last}`);
}

/** What a blocked run's agent does now where that says more than the blocker:
 * what the person can act on, or work that goes on. */
function goesOn({ launchState, runtime, blockedReason }: ScheduleOccurrence): string | undefined {
	if (launchState !== "started") return undefined;
	switch (scheduleRuntimeStatus(runtime)) {
		case "signedOut":
			return t("agents.status.signedOut");
		case "approvalRequired":
			return t("agents.status.approvalRequired");
		case "inputRequired":
			return blockedReason === "usage_limit" ? undefined : t("agents.update.state.attention");
		case "providerWorking":
			return t("automations.providerWorking");
		default:
			return undefined;
	}
}

export function occurrenceStatus(occurrence: ScheduleOccurrence): string {
	if (occurrence.agentId !== undefined) return promptStatus(occurrence);
	if (occurrence.run?.completed) return t("automations.reportReceived");
	if (occurrence.run?.blockedBy) return t("automations.awaitingDecision");
	if (occurrence.accountKeep)
		return accountKeptText(
			occurrence.accountKeep.account,
			occurrence.accountKeep.keptFor,
		);
	const { launchState, errorCode, blockedReason } = occurrence;
	const ended = providerShutdownMessage(scheduledShutdownProvider(errorCode));
	if (ended) return ended;
	// A declined folder or a skipped run says more than "folder trust".
	if (
		launchState === "failed" &&
		errorCode &&
		typeof START_FAILURES[errorCode] === "string"
	)
		return t(START_FAILURES[errorCode]);
	const status = scheduleRuntimeStatus(occurrence.runtime);
	if (launchState === "pending" && status === "folderWaits") return t("automations.folderWaits");
	if (blockedReason) {
		const now = goesOn(occurrence);
		if (now) return now;
		// The blocker says why a turn failed or an agent stopped. After a folder
		// hold the run went on, and ended for another reason.
		if (launchState === "started" && blockedReason === "folder_trust") {
			switch (status) {
				case "asleep":
				case "stopped":
				case "exitedWithoutReport":
				case "turnFailed":
				case "providerError":
					return t(`automations.${status}`);
			}
		}
		const reason = t(BLOCKED.get(blockedReason)?.run ?? "automations.blocked.unknown");
		if (launchState === "failed" && blockedReason === "folder_trust")
			return `${t("automations.startFailed")} · ${reason}`;
		return reason;
	}
	if (launchState === "failed") return t("automations.startFailed");
	if (launchState === "pending") return t("automations.queued");
	if (status && status !== "folderWaits") return t(`automations.${status}`);
	return t("automations.awaitingReport");
}

/** The runs as the list shows them, newest first: each stretch of runs skipped
 * behind the same question is one line. */
export function foldSkippedRuns(runs: readonly ScheduleOccurrence[]): ScheduleOccurrence[][] {
	const lines: ScheduleOccurrence[][] = [];
	const skipped = (run: ScheduleOccurrence | undefined) => run?.errorCode === SKIPPED_FOR_FOLDER;
	for (const run of runs) {
		const line = lines[lines.length - 1];
		if (line && skipped(run) && skipped(line[0])) line.push(run);
		else lines.push([run]);
	}
	return lines;
}

/** What a refused change says in words. */
const REFUSALS: ReadonlyMap<string, string> = new Map([
	["model_selection_unsupported", "agents.startFailure.modelUnsupported"],
	["schedule_revision_conflict", "automations.conflict"],
	// Saved as on, by a resume or an edit, while its agent can't take a prompt.
	[AGENT_ENDED, "automations.agentPrompt.notChanged"],
	[AGENT_NOT_FOUND, "automations.agentPrompt.notChanged"],
]);

export function scheduleErrorMessage(error: unknown): string {
	const refusal =
		error instanceof DureBackendRequestError
			? REFUSALS.get(error.code)
			: undefined;
	if (refusal) return t(refusal);
	return error instanceof Error
		? error.message
		: t("automations.requestFailed");
}

export function scheduleDraft(schedule: AutomationSchedule): ScheduleDraft {
	const { name, enabled, expression, timezone, runTemplate, agentPrompt } =
		schedule;
	return {
		name,
		enabled,
		expression,
		timezone,
		...(agentPrompt
			? { agentPrompt: { ...agentPrompt } }
			: { runTemplate: structuredClone(runTemplate) }),
	};
}

/** Record the app's Default agent pane choice on a schedule as it is saved,
 * so its runs start where the user's new agents do. Chat is the backend
 * default, so only Terminal is recorded; saving under Chat clears it. A
 * schedule that sends to an agent that exists starts none. */
export function withScheduleInteractionPreference<Draft extends ScheduleDraft>(
	draft: Draft,
	preference: "native_cli" | undefined,
): Draft {
	if (!draft.runTemplate) return draft;
	const { interactionPreference: _recorded, ...runTemplate } =
		draft.runTemplate;
	return {
		...draft,
		runTemplate:
			preference === undefined
				? runTemplate
				: { ...runTemplate, interactionPreference: preference },
	};
}

export function isScheduleDraftValid(draft: ScheduleDraft): boolean {
	const template = draft.runTemplate;
	return !!(
		draft.name.trim() &&
		draft.expression.trim() &&
		draft.timezone.trim() &&
		(template
			? template.projectId &&
				template.prompt.trim() &&
				(template.model === undefined ||
					isProviderModelSelection(template.model)) &&
				(template.effort === undefined ||
					isProviderEffortSelection(template.effort))
			: draft.agentPrompt.prompt.trim())
	);
}

export const SCHEDULE_PROVIDERS = ACTIVE_PROVIDER_IDS.filter((id) => PROVIDERS[id].workflowDelegate);

export function newScheduleDraft(): Extract<
	ScheduleDraft,
	{ runTemplate: ScheduleTemplate }
> {
	return {
		name: "",
		enabled: false,
		expression: "0 9 * * 1-5",
		timezone: Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC",
		runTemplate: {
			projectId: "",
			providerId: "claude",
			prompt: "",
		},
	};
}

// Why a start's step failed, in one sentence for the person (#2635). The
// sentence comes from the backend's code where one says more, else from the
// step, else it is the general one. The step, the code and any evidence stay
// out of it: `startStepDetails` has them, for a report. The desktop and the
// phone share this table; each passes the `t` of its own catalogs.
import { PROVIDERS, providerShutdown } from "@/lib/agents/providerCatalog";
import { isWindowsFilePath } from "@/lib/files/externalFileDrop";
import { asRecord } from "@/lib/payloadGuards";
import type { Provider } from "@/types";
import {
	AGENT_LOGIN_FAILURES,
	RESUME_LOGIN_REFUSALS,
} from "../../../cli/lib/contracts/agent-login-failures.mjs";

type Translate = (key: string, vars?: Record<string, string>) => string;

/** A failed step, as facts. */
export interface StartStepFailure {
	stage: string;
	errorCode: string;
	/** A provider can refuse the start before it records a step. */
	reasonCode?: string;
	integrationMissing?: boolean;
	/** One line of evidence, in the failing layer's own words. */
	detail?: string;
	providerId?: string;
	/** The branch of the worktree the start was to make. Without one the start
	 *  makes no worktree. Null when the branch name was withheld. */
	branch?: string | null;
	/** The agent runs in its provider's cloud, not on a computer of the person's. */
	cloud?: boolean;
	/** The start can only go on with the account it has. */
	sameAccount?: boolean;
	/** The sentence, where the caller has a better one. */
	sentence?: string;
}

export const START_LOGIN_CODES: ReadonlySet<string> = new Set([
	...AGENT_LOGIN_FAILURES,
	...Object.keys(RESUME_LOGIN_REFUSALS),
]);
const RUNTIME_NO_ROOM = "claude_conversation_runtime_no_room";
const BRANCH_OPEN = "workspace_branch_already_checked_out";
export const FOLDER_GONE = "agent_runtime_workspace_unavailable";
/** The start waits for the person to trust its folder (#3460). */
export const FOLDER_WAITING = "agent_spawn_waiting_for_folder_trust";
const NOT_A_REPOSITORY: ReadonlySet<string> = new Set([
	"workspace_project_root_invalid",
	"workspace_repository_unavailable",
]);
/** The program runs; what failed is Dure's record of it. */
const NOT_CONNECTED: ReadonlySet<string> = new Set([
	"agent_spawn_native_binding_failed",
	"agent_spawn_runtime_selection_failed",
]);
/** A longer reason of Git's is several of its lines joined into one, and one
 *  that goes on about the cleanup holds a code (`with_cleanup_problem`). */
const MAX_GIT_REASON = 200;
const shortGitReason = (detail: string | undefined): detail is string =>
	detail !== undefined && detail.length <= MAX_GIT_REASON && !detail.includes("cleanup incomplete: ");

const PREFLIGHT = "agent_spawn_provider_preflight_failed";
const UNAVAILABLE = "agent_spawn_provider_unavailable";
const isProviderRefusal = (code: unknown): code is typeof PREFLIGHT | typeof UNAVAILABLE =>
	code === PREFLIGHT || code === UNAVAILABLE;

/** The backend's folder can be on a different OS from the client. */
export const isStartFolder = (path: string): boolean =>
	(path.startsWith("/") && path.length > 1) || isWindowsFilePath(path);

/** Git is missing where the agent starts, or may not run there. */
const GIT_UNAVAILABLE: ReadonlySet<unknown> = new Set(["workspace_git_unavailable", "worktree_git_unavailable"]);

/** A preview or apply refusal has no stage. It is about Git, or about a
 * provider check, which only two errors name; other operations use reasonCode
 * for unrelated things. */
export function startRefusal(cause: unknown): StartStepFailure | undefined {
	const error = asRecord(cause);
	const code = error?.code;
	if (typeof code === "string" && GIT_UNAVAILABLE.has(code)) return { stage: "", errorCode: code };
	if (!isProviderRefusal(code)) return undefined;
	const details = asRecord(error?.details);
	const reasonCode = details?.reasonCode;
	return {
		stage: "",
		errorCode: code,
		providerId: typeof details?.providerId === "string" ? details.providerId : undefined,
		reasonCode: typeof reasonCode === "string" && reasonCode ? reasonCode : undefined,
		// The app publishes the document on startup. It can't fix a bad
		// configuration or a file the backend couldn't write.
		integrationMissing:
			(details?.requirement === "integration_document_missing" || details?.requirement === "integration_provider_unpublished") &&
			!details.integrationFault,
	};
}

type PlaceWords = { here: string; there?: string };
type ProviderWords = PlaceWords & { refusal: string; ipc?: string };
const missing = {
	here: "agents.startFailure.programMissingHere",
	there: "agents.startFailure.programMissingThere",
	ipc: "ipc.dureRun.providerNotFound",
};
const terminal = {
	refusal: PREFLIGHT,
	here: "agents.startFailure.terminalReportHere",
	there: "agents.startFailure.terminalReportThere",
};
/** The same for an agent that also runs in Chat. */
const terminalNotChat = {
	here: "agents.startFailure.terminalUseChatHere",
	there: "agents.startFailure.terminalUseChatThere",
};
const resume = { refusal: PREFLIGHT, here: "agents.startFailure.resumeUnsupported" };

/** Provider checks are typed. Only Claude's two runtime errors need facts
 * from the line written by claude-runtime-provision.mjs. */
const RUNTIME_SENTENCES = new Map<string, ProviderWords | (PlaceWords & { facts: RegExp })>([
	["provider_executable_unavailable", { refusal: PREFLIGHT, ...missing }],
	["provider_executable_not_found", { refusal: UNAVAILABLE, ...missing }],
	["provider_executable_not_executable", {
		refusal: UNAVAILABLE, ipc: "ipc.dureRun.providerNotExecutable",
		here: "agents.startFailure.programBlockedHere", there: "agents.startFailure.programBlockedThere",
	}],
	["provider_executable_lookup_failed", {
		refusal: UNAVAILABLE, ipc: "ipc.dureRun.providerLookupFailed",
		here: "agents.startFailure.programUnreadableHere", there: "agents.startFailure.programUnreadableThere",
	}],
	["provider_executable_path_missing", {
		refusal: UNAVAILABLE, ipc: "ipc.dureRun.providerPathMissing",
		here: "agents.startFailure.pathMissingHere", there: "agents.startFailure.pathMissingThere",
	}],
	["permission_mode_unsupported", { refusal: PREFLIGHT, here: "agents.startFailure.permissionUnsupported" }],
	["model_selection_unsupported", { refusal: PREFLIGHT, here: "agents.startFailure.modelUnsupported" }],
	["effort_selection_unsupported", { refusal: PREFLIGHT, here: "agents.startFailure.effortUnsupported" }],
	["conversation_resume_unsupported", resume],
	["conversation_resume_identity_invalid", resume],
	["launch_plan_missing", terminal],
	["provider_runtime_integration_unavailable", terminal],
	["provider_runtime_integration_invalid", terminal],
	["provider_runtime_integration_unsupported", terminal],
	["provider_launch_settings_unsupported", terminal],
	["provider_launch_settings_unavailable", {
		refusal: PREFLIGHT,
		here: "agents.startFailure.settingsUnavailableHere", there: "agents.startFailure.settingsUnavailableThere",
	}],
	[
		RUNTIME_NO_ROOM,
		{
			facts: /needs (?<needed>\d{1,6}) MB in this host's home, and (?<free>\d{1,6}) MB is free/,
			here: "agents.quickDispatch.claudeRoomHere",
			there: "agents.quickDispatch.claudeRoom",
		},
	],
	[
		"claude_conversation_runtime_changed",
		{
			facts: /Delete the folder (?<folder>.+) on this host and start the chat again/,
			here: "agents.quickDispatch.claudeChangedHere",
			there: "agents.quickDispatch.claudeChanged",
		},
	],
]);

/** Whether starting again as it was can help. It can't until the person has
 *  changed something, for the codes here. */
export const startAgainCanHelp = (code: string): boolean =>
	!(
		code === RUNTIME_NO_ROOM ||
		code === BRANCH_OPEN ||
		code === FOLDER_GONE ||
		NOT_A_REPOSITORY.has(code) ||
		START_LOGIN_CODES.has(code)
	);

/** The transport has no computer name. Its existing setup message is also
 * used by callers that don't present the start themselves. */
export function providerSetupWords(code: string, reason: unknown): ProviderWords | undefined {
	const words = typeof reason === "string" && RUNTIME_SENTENCES.get(reason);
	return words && "refusal" in words && words.refusal === code ? words : undefined;
}

function runtimeSentence(
	{ errorCode, reasonCode, integrationMissing, detail, providerId }: StartStepFailure,
	hostName: string | null,
	t: Translate,
): string | undefined {
	if (isProviderRefusal(errorCode)) {
		const check = providerSetupWords(errorCode, reasonCode);
		if (!check) return t("agents.startFailure.general");
		const words: PlaceWords =
			check === terminal && PROVIDERS[providerId as Provider]?.structuredChat ? terminalNotChat : check;
		if (reasonCode === "provider_runtime_integration_unavailable" && integrationMissing) {
			return hostName === null
				? t("agents.startFailure.terminalSetupHere")
				: t("agents.startFailure.terminalSetupThere", { host: hostName });
		}
		return hostName === null || !words.there ? t(words.here) : t(words.there, { host: hostName });
	}
	const sentence = RUNTIME_SENTENCES.get(errorCode);
	if (!sentence || !("facts" in sentence) || !detail) return undefined;
	const facts = sentence.facts.exec(detail)?.groups;
	if (!facts) return detail;
	if (facts.folder && !isStartFolder(facts.folder)) return detail;
	return hostName === null || !sentence.there ? t(sentence.here, facts) : t(sentence.there, { ...facts, host: hostName });
}

function worktreeSentence({ errorCode, detail, branch }: StartStepFailure, t: Translate): string {
	if (!branch && branch !== null) return t("agents.startFailure.general");
	if (branch && errorCode === BRANCH_OPEN) return t("agents.startFailure.branchOpen", { branch });
	if (errorCode === "workspace_git_timeout") return t("agents.startFailure.gitTimeout");
	if (NOT_A_REPOSITORY.has(errorCode)) return t("agents.startFailure.notRepository");
	const said = t("agents.startFailure.worktree");
	return errorCode === "worktree_git_failed" && shortGitReason(detail)
		? `${said} ${detail}`
		: said;
}

/** What a person reads about a step that failed on `hostName` (null for this
 *  computer). */
export function startStepSentence(step: StartStepFailure, hostName: string | null, t: Translate, language: string): string {
	if (step.reasonCode === "provider_service_ended" || step.errorCode === "provider_service_ended") {
		const ended = providerShutdown(step.providerId, language);
		if (ended) return t("agents.startFailure.providerShutdown", ended);
	}
	const said = step.sentence ?? runtimeSentence(step, hostName, t);
	if (said) return said;
	const { stage, errorCode, providerId, cloud } = step;
	if (START_LOGIN_CODES.has(errorCode)) {
		return t(step.sameAccount ? "agents.startFailure.signInSameAccount" : "agents.startFailure.signIn");
	}
	if (errorCode === FOLDER_GONE) return t("agents.startFailure.folderGone");
	if (GIT_UNAVAILABLE.has(errorCode)) {
		return hostName === null
			? t("agents.startFailure.gitUnavailableHere")
			: t("agents.startFailure.gitUnavailableThere", { host: hostName });
	}
	if (errorCode === FOLDER_WAITING) return t("agents.startFailure.folderWaiting");
	if (stage === "worktree") return worktreeSentence(step, t);
	if (stage === "prompt_delivery" || stage === "structured_prompt_delivery") {
		return t("agents.startFailure.messageNotDelivered");
	}
	const provider = PROVIDERS[providerId as Provider]?.label;
	if (!provider || cloud) return t("agents.startFailure.general");
	if (NOT_CONNECTED.has(errorCode)) return t("agents.startFailure.notConnected", { provider });
	const place = { provider, host: hostName ?? "" };
	if (stage === "structured_launch") {
		return t(hostName === null ? "agents.startFailure.chatHere" : "agents.startFailure.chatThere", place);
	}
	if (stage === "runtime_launch") {
		return t(hostName === null ? "agents.startFailure.terminalHere" : "agents.startFailure.terminalThere", place);
	}
	return t("agents.startFailure.general");
}

/** The step, the code and the evidence, for a report. */
export const startStepDetails = ({ stage, errorCode, reasonCode, detail }: StartStepFailure): string =>
	[stage, errorCode, reasonCode, detail].filter(Boolean).join("\n");

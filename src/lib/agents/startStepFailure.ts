// Why a start's step failed, in one sentence for the person (#2635). The
// sentence comes from the backend's code where one says more, else from the
// step, else it is the general one. The step, the code and any evidence stay
// out of it: `startFailureDetails` has them, for a report.
import { PROVIDERS } from "@/lib/agents/providerCatalog";
import { t } from "@/lib/i18n";
import { asRecord } from "@/lib/payloadGuards";
import type { Provider } from "@/types";
import {
	AGENT_LOGIN_FAILURES,
	RESUME_LOGIN_REFUSALS,
} from "../../../cli/lib/contracts/agent-login-failures.mjs";

/** The code of an error that says which step of a start failed. */
export const START_STEP_FAILED = "agent_run_stage_failed";

/** What such an error carries in its details. */
export interface StartStepFailure {
	stage: string;
	errorCode: string;
	/** One line of evidence, in the failing layer's own words. */
	detail?: string;
	providerId?: string;
	/** The branch of the worktree the start was to make. Without one the start
	 *  makes no worktree. */
	branch?: string;
	/** The agent runs in its provider's cloud, not on a computer of the person's. */
	cloud?: boolean;
	/** The start can only go on with the account it has. */
	sameAccount?: boolean;
	/** The sentence, where the caller has a better one. */
	sentence?: string;
}

const LOGIN_CODES: ReadonlySet<string> = new Set([
	...AGENT_LOGIN_FAILURES,
	...Object.keys(RESUME_LOGIN_REFUSALS),
]);
const RUNTIME_NO_ROOM = "claude_conversation_runtime_no_room";
const BRANCH_OPEN = "workspace_branch_already_checked_out";
const FOLDER_GONE = "agent_runtime_workspace_unavailable";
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

/** The sentences for a backend's codes whose detail is one English line,
 *  written by claude-runtime-provision.mjs, and the facts to take from it. */
const RUNTIME_SENTENCES: ReadonlyMap<string, { facts: RegExp; here: string; there: string }> = new Map([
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
			// Always a path with slashes: a backend runs only on Unix.
			facts: /Delete the folder (?<folder>\/.+) on this host and start the chat again/,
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
		LOGIN_CODES.has(code)
	);

/** The failed step an error carries, if it is about one. */
export function startStepFailure(cause: unknown): StartStepFailure | undefined {
	const error = asRecord(cause);
	const details = asRecord(error?.details);
	if (error?.code !== START_STEP_FAILED || typeof details?.errorCode !== "string") return undefined;
	const text = (value: unknown) => (typeof value === "string" && value ? value : undefined);
	return {
		stage: text(details.stage) ?? "",
		errorCode: details.errorCode,
		detail: text(details.detail),
		providerId: text(details.providerId),
		branch: text(details.branch),
		cloud: details.cloud === true,
		sameAccount: details.sameAccount === true,
		sentence: text(details.sentence),
	};
}

function runtimeSentence({ errorCode, detail }: StartStepFailure, hostName: string | null): string | undefined {
	const sentence = RUNTIME_SENTENCES.get(errorCode);
	if (!sentence || !detail) return undefined;
	const facts = sentence.facts.exec(detail)?.groups;
	if (!facts) return detail;
	return hostName === null ? t(sentence.here, facts) : t(sentence.there, { ...facts, host: hostName });
}

function worktreeSentence({ errorCode, detail, branch }: StartStepFailure): string {
	if (!branch) return t("agents.startFailure.general");
	if (errorCode === BRANCH_OPEN) return t("agents.startFailure.branchOpen", { branch });
	if (errorCode === "workspace_git_timeout") return t("agents.startFailure.gitTimeout");
	if (NOT_A_REPOSITORY.has(errorCode)) return t("agents.startFailure.notRepository");
	const said = t("agents.startFailure.worktree");
	return errorCode === "worktree_git_failed" && shortGitReason(detail)
		? `${said} ${detail}`
		: said;
}

/** What a person reads about a step that failed on `hostName` (null for this
 *  computer). */
export function startStepSentence(step: StartStepFailure, hostName: string | null): string {
	const said = step.sentence ?? runtimeSentence(step, hostName);
	if (said) return said;
	const { stage, errorCode, providerId, cloud } = step;
	if (LOGIN_CODES.has(errorCode)) {
		return t(step.sameAccount ? "agents.startFailure.signInSameAccount" : "agents.startFailure.signIn");
	}
	if (errorCode === FOLDER_GONE) return t("agents.startFailure.folderGone");
	if (stage === "worktree") return worktreeSentence(step);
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

/** The step, the code and the evidence of a failed step, for a report; the code
 *  alone of a failure that says nothing else. Undefined for a failure with words
 *  of its own, which may come with help, such as an install guide. */
export function startFailureDetails(cause: unknown): string | undefined {
	const step = startStepFailure(cause);
	if (step) return [step.stage, step.errorCode, step.detail].filter(Boolean).join("\n");
	const error = asRecord(cause);
	if (typeof error?.code !== "string") return undefined;
	const wordless = error.message === error.code || error.message === t("agents.startFailure.general");
	return wordless ? error.code : undefined;
}

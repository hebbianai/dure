// Pure presentation and precedence helpers for unfinished-agent notices in Work (#4859).
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { t } from "@/lib/i18n";
import type { AgentUnfinishedV1 } from "@/lib/ipc/dureAgentUnfinished";
import type { AgentNow } from "@/lib/work/agentNow";
import type { RowAgentNow } from "@/lib/work/rowAgentNow";
import {
	branchWrapParts,
	unfinishedDetailClauses,
	unfinishedHeadlineKey,
} from "@/lib/work/unfinishedCopy";

export { branchWrapParts };

/** Single owner for whether a display state is quiet enough for an unfinished
 * notice. Unobserved `"unknown"`, active `"working"`/`"connecting"`, errors,
 * limits, sign-in prompts, and pending approval/input always take precedence. */
export function displayStateAllowsUnfinished(
	state: AgentDisplayState | undefined,
): boolean {
	return state === "exited" || state === "waiting";
}

/** Single owner for whether a Work row's current status (`rowAgentNow`) allows
 * showing the quiet unfinished summary line instead of a higher-priority state. */
export function rowNowAllowsUnfinished(
	now: RowAgentNow | undefined,
	{
		displayState,
		session,
		awaitingFirstStart = false,
	}: {
		readonly displayState?: AgentDisplayState;
		readonly session?: "live" | "unreached" | "ended";
		readonly awaitingFirstStart?: boolean;
	},
): boolean {
	if (session === "unreached" || awaitingFirstStart) return false;
	if (!now) {
		return displayState === undefined || displayStateAllowsUnfinished(displayState);
	}
	if (now.kind !== "notRunning" && now.kind !== "exitedUnexpectedly") {
		return false;
	}
	return !now.restsAfterFailure && !now.messageWaits;
}

/** Single owner for whether a conversation status bar (`agentNow`) allows
 * rendering `WorkUnfinishedBar` without hiding unreachable, departed, sign-in,
 * active, waiting, or failure states. */
export function agentNowAllowsUnfinished(
	now: AgentNow | undefined,
	{
		departed = false,
		displayState,
		needsSignIn = false,
		restingAfterFailure = false,
	}: {
		readonly departed?: boolean;
		readonly displayState?: AgentDisplayState;
		readonly needsSignIn?: boolean;
		readonly restingAfterFailure?: boolean;
	},
): boolean {
	if (departed || needsSignIn || restingAfterFailure) return false;
	if (!now) {
		return displayState === undefined || displayStateAllowsUnfinished(displayState);
	}
	if (now.kind !== "away") return false;
	return now.display === "exited" && !now.restsAfterFailure;
}

/** Primary short phrase for why the agent did not finish. Explicit stops say
 * "Stopped without a result"; ended and rested agents say "Ended without a result". */
function unfinishedHeadline(entry: AgentUnfinishedV1): string {
	return t(unfinishedHeadlineKey(entry.trigger));
}

/** Concise detail string joined with ` · `, or undefined when none applies. */
function unfinishedDetail(entry: AgentUnfinishedV1): string | undefined {
	const clauses = unfinishedDetailClauses(entry);
	if (clauses.length === 0) return undefined;
	return clauses.map((clause) => t(clause.key, clause.vars)).join(" · ");
}

/** Single-line / wrapped summary shown beneath the agent's name in Work's list. */
export function unfinishedRowLine(entry: AgentUnfinishedV1): string {
	const headline = unfinishedHeadline(entry);
	const detail = unfinishedDetail(entry);
	return detail ? `${headline} · ${detail}` : headline;
}

export interface UnfinishedBarParts {
	readonly headline: string;
	readonly detail?: string;
	readonly lastSentence?: string;
}

/** Structured copy parts rendered inside the quiet conversation bar. */
export function unfinishedBarParts(
	entry: AgentUnfinishedV1,
): UnfinishedBarParts {
	const detail = unfinishedDetail(entry);
	return {
		headline: unfinishedHeadline(entry),
		...(detail ? { detail } : {}),
		...(entry.lastSentence ? { lastSentence: entry.lastSentence } : {}),
	};
}

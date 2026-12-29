// Pure presentation and precedence helpers for unfinished-agent notices in Work (#4859).
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { t } from "@/lib/i18n";
import type {
	AgentUnfinishedCauseV1,
	AgentUnfinishedTriggerV1,
	AgentUnfinishedV1,
	AgentUnfinishedWorktreeV1,
} from "@/lib/ipc/dureAgentUnfinished";
import type { AgentNow } from "@/lib/work/agentNow";
import type { RowAgentNow } from "@/lib/work/rowAgentNow";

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
function unfinishedHeadline(trigger: AgentUnfinishedTriggerV1): string {
	return trigger === "stopped"
		? t("work.unfinished.stopped")
		: t("work.unfinished.ended");
}

/** Concise worktree fact string joined with ` · `, or undefined when clean. */
function unfinishedWorktreeDetail(
	worktree: AgentUnfinishedWorktreeV1 | undefined,
): string | undefined {
	if (!worktree) return undefined;
	const parts: string[] = [];
	if (worktree.uncommittedFiles > 0) {
		parts.push(
			worktree.uncommittedFiles === 1
				? t("work.unfinished.uncommittedOne")
				: t("work.unfinished.uncommittedOther", {
						count: worktree.uncommittedFiles,
					}),
		);
	}
	if (worktree.unpushedCommits > 0) {
		if (worktree.branch) {
			parts.push(
				worktree.unpushedCommits === 1
					? t("work.unfinished.unpushedBranchOne", { branch: worktree.branch })
					: t("work.unfinished.unpushedBranchOther", {
							count: worktree.unpushedCommits,
							branch: worktree.branch,
						}),
			);
		} else {
			parts.push(
				worktree.unpushedCommits === 1
					? t("work.unfinished.unpushedOne")
					: t("work.unfinished.unpushedOther", {
							count: worktree.unpushedCommits,
						}),
			);
		}
	}
	return parts.length > 0 ? parts.join(" · ") : undefined;
}

/** Secondary structural cause shown when there are no worktree facts to name. */
function unfinishedCauseDetail(
	cause: AgentUnfinishedCauseV1 | undefined,
): string | undefined {
	if (cause === "no_completed_turn") return t("work.unfinished.noCompletedTurn");
	if (cause === "cut_off") return t("work.unfinished.cutOff");
	return undefined;
}

/** Single-line / two-line summary shown beneath the agent's name in Work's list. */
export function unfinishedRowLine(entry: AgentUnfinishedV1): string {
	const headline = unfinishedHeadline(entry.trigger);
	const detail =
		unfinishedWorktreeDetail(entry.worktree) ??
		unfinishedCauseDetail(entry.cause);
	return detail ? `${headline} · ${detail}` : headline;
}

export interface UnfinishedBarParts {
	readonly headline: string;
	readonly detail?: string;
	readonly lastSentence?: string;
}

/** Splits a branch name into slash-delimited segments so a line break falls
 * only after `/` and each segment between slashes stays whole (#4859). */
export function branchWrapParts(
	branch: string | undefined,
): readonly string[] {
	if (!branch) return [];
	return branch.match(/[^/]+\/?|\//g) ?? [];
}

/** Structured copy parts rendered inside the quiet conversation bar. */
export function unfinishedBarParts(
	entry: AgentUnfinishedV1,
): UnfinishedBarParts {
	const detail =
		unfinishedWorktreeDetail(entry.worktree) ??
		unfinishedCauseDetail(entry.cause);
	return {
		headline: unfinishedHeadline(entry.trigger),
		...(detail ? { detail } : {}),
		...(entry.lastSentence ? { lastSentence: entry.lastSentence } : {}),
	};
}

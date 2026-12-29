// Pure presentation helpers for unfinished-agent notices in Work (#4859).
import { unfinishedKey } from "@/lib/agents/agentUnfinishedStore";
import { t } from "@/lib/i18n";
import type {
	AgentUnfinishedCauseV1,
	AgentUnfinishedTriggerV1,
	AgentUnfinishedV1,
	AgentUnfinishedWorktreeV1,
} from "@/lib/ipc/dureAgentUnfinished";
import { liveDirectAgentId } from "@/lib/team/recentConversations";
import type { WorkConversationRow } from "@/lib/work/conversationList";

/** Resolves the backend-qualified unfinished store key for a Work row,
 * supporting both listed app agents and unlisted direct-conversation agents. */
export function workRowUnfinishedKey(
	row: WorkConversationRow,
): string | undefined {
	if (row.agent) {
		return unfinishedKey(row.agent.profile, row.agent.id);
	}
	if (row.direct) {
		const agentId = liveDirectAgentId(row.direct);
		if (agentId) return unfinishedKey(row.direct.source.profile, agentId);
	}
	return undefined;
}

/** Primary short phrase for why the agent did not finish. Explicit stops say
 * "Stopped without a result"; ended and rested agents say "Ended without a result". */
export function unfinishedHeadline(trigger: AgentUnfinishedTriggerV1): string {
	return trigger === "stopped"
		? t("work.unfinished.stopped")
		: t("work.unfinished.ended");
}

/** Concise worktree fact string joined with ` · `, or undefined when clean. */
export function unfinishedWorktreeDetail(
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
export function unfinishedCauseDetail(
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

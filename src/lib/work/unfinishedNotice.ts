// Pure presentation and precedence helpers for unfinished-agent notices in Work (#4859).
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { listOf, t } from "@/lib/i18n";
import type { AgentUnfinishedV1 } from "@/lib/ipc/dureAgentUnfinished";
import type { WorkClaimProgressV1 } from "@/lib/ipc/dureWorkClaims";
import { parseClaimIssueNumber } from "@/lib/work/workTeamGithub";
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

function noWorkerReason({ evidence, lead }: WorkClaimProgressV1) {
	if (!evidence.some((entry) => entry.kind === "pull_request") &&
		evidence.some((entry) => entry.kind === "run" && entry.agentId !== lead &&
			(entry.status === "ended" || entry.status === "interrupted"))) return "worker";
	if (evidence.some((entry) => entry.kind === "queued_start" && entry.interrupted)) return "start";
	return "plain";
}

/** The row reads the whole sentence. The bar can link each issue in place,
 * even when two repositories have the same issue number. */
export function claimNotice(claims: readonly WorkClaimProgressV1[] | undefined) {
	if (!claims?.length) return;
	const groups: Record<ReturnType<typeof noWorkerReason>, WorkClaimProgressV1[]> = {
		worker: [], start: [], plain: [],
	};
	for (const claim of claims) {
		if (claim.state === "no_worker") groups[noWorkerReason(claim)].push(claim);
	}
	const reason = (["worker", "start", "plain"] as const).find((key) => groups[key].length);
	if (!reason) return;
	const selected = groups[reason];
	const items = selected.slice(0, 2);
	const labels = items.map(({ issue }) => {
		const number = parseClaimIssueNumber(issue);
		return number ? `#${number}` : issue;
	});
	const count = selected.length - items.length;
	if (count > 0) {
		labels.push(count === 1 ? t("work.unfinished.moreOne") : t("work.unfinished.moreOther", { count }));
	}
	const issues = listOf(labels, {
		serialComma: false,
		disjunction: reason === "plain" && selected.length === 2,
	});
	const one = selected.length === 1;
	const text = reason === "worker"
		? t(one ? "work.unfinished.workerEndedOne" : "work.unfinished.workerEndedOther", { issues })
		: reason === "start"
			? t(one ? "work.unfinished.startInterruptedOne" : "work.unfinished.startInterruptedOther", { issues })
			: t(one ? "work.unfinished.noWorkerOne" : "work.unfinished.noWorkerOther", { issues });
	let offset = 0;
	const parts = items.map((item, index) => {
		const label = labels[index];
		const at = text.indexOf(label, offset);
		const before = text.slice(offset, at);
		offset = at + label.length;
		// An inline link can wrap separately from a following list comma.
		const punctuation = text.slice(offset).match(/^\p{P}/u)?.[0] ?? "";
		offset += punctuation.length;
		return { item, before, label, punctuation };
	});
	return { text, parts, after: text.slice(offset) };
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

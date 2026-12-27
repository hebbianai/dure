// Quiet in-place progress projection for long-running Work direct
// conversations (#3568, #2967). Pure over existing backend progress and live
// runtime observations; never wakes any model or creates extra timeline items.
import type { PrincipalId, TeamConversationProgress, TeamMessage } from "@/lib/team/teamModel";
import type { AgentNow } from "@/lib/work/agentNow";

/** Wait threshold before showing the quiet progress line when the side pane is closed. */
export const QUIET_PROGRESS_AFTER_MS = 60_000;

export type QuietProgressDetail =
	| { readonly kind: "finding"; readonly text: string; readonly updatedAtMs?: number }
	| { readonly kind: "step"; readonly text: string }
	| { readonly kind: "activity"; readonly atMs: number; readonly nowMs: number };

/** Earliest timestamp of the person's contiguous trailing unanswered messages
 * (ignoring threaded replies). Sending a follow-up during the same long turn
 * preserves the start of the unanswered stretch instead of resetting the
 * one-minute quiet progress threshold. */
export function unansweredStretchSinceMs(
	messages: readonly Pick<TeamMessage, "author" | "createdAtMs" | "threadRoot">[] | undefined,
	viewer: PrincipalId,
): number | undefined {
	let earliest: number | undefined;
	for (let index = (messages?.length ?? 0) - 1; index >= 0; index -= 1) {
		const message = messages?.[index];
		if (message === undefined || message.threadRoot !== undefined) continue;
		if (message.author !== viewer) break;
		earliest = earliest === undefined ? message.createdAtMs : Math.min(earliest, message.createdAtMs);
	}
	return earliest;
}

/** Resolves what the single quiet progress line displays in place when the
 * side pane is closed and an unanswered person request has waited at least
 * `QUIET_PROGRESS_AFTER_MS`.
 *
 * Priority:
 * 1. Complete person-facing interim finding (`progress.summary`).
 * 2. Verified reported program step (`now.reported`).
 * 3. Last verified activity timestamp and its age (`progress.activityAtMs` or
 *    live-observed runtime activity timestamp). */
export function quietProgressDetail({
	now,
	sideOpen,
	progress,
	stretchSinceMs,
	liveActivityAtMs,
	nowMs,
}: {
	readonly now: AgentNow | undefined;
	readonly sideOpen: boolean;
	readonly progress: TeamConversationProgress | undefined;
	readonly stretchSinceMs: number | undefined;
	readonly liveActivityAtMs?: number;
	readonly nowMs: number;
}): QuietProgressDetail | undefined {
	if (sideOpen || now?.kind !== "responding" || now.unconfirmed) return undefined;
	if (stretchSinceMs === undefined || nowMs - stretchSinceMs < QUIET_PROGRESS_AFTER_MS) {
		return undefined;
	}
	const summary = progress?.summary?.trim();
	if (summary) {
		return {
			kind: "finding",
			text: summary,
			...(progress?.updatedAtMs !== undefined ? { updatedAtMs: progress.updatedAtMs } : {}),
		};
	}
	if (now.reported) {
		return { kind: "step", text: now.reported };
	}
	const activityAtMs = progress?.activityAtMs ?? liveActivityAtMs;
	if (activityAtMs !== undefined && activityAtMs > 0 && activityAtMs <= nowMs) {
		return { kind: "activity", atMs: activityAtMs, nowMs };
	}
	return undefined;
}

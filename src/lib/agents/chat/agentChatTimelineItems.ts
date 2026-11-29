import {
	type AgentChatProjectedRow,
	type AgentChatRowSegment,
	type AgentChatTranscriptBlock,
	type AgentChatTurnBlock,
	segmentAgentChatRows,
	segmentTranscriptBlocks,
} from "@/lib/agents/chat/agentChatProjection";
import { presentLifecycleRow } from "@/lib/agents/chat/lifecycleRowPresentation";
import type { TurnFailureReason } from "@/lib/agents/chat/turnFailureReason";

/** What a finished turn's footer says. A completed turn is the norm and
 * stays quiet. The footer names how long the turn worked once that took a
 * minute or more. It names how the turn ended only when it did not
 * complete. */
export interface AgentChatTurnNote {
	workedMs: number | null;
	outcome: {
		state: Exclude<AgentChatTurnBlock["state"], "active" | "completed">;
		failureReason?: TurnFailureReason;
	} | null;
}

export type AgentChatTimelineItem = {
	key: string;
	/** True when the item ends its block: a standalone row or a finished
	 * turn's last item. The gap after it then separates blocks rather than
	 * rows within a turn. */
	closes: boolean;
	/** Set on a finished turn's last item: the turn's whole response, which
	 * its copy control copies. That item is the footer when there is one,
	 * since the footer row already has room, and the last segment otherwise. */
	copyText?: string;
} & (
	| {
			kind: "segment";
			segment: AgentChatRowSegment;
			turn: AgentChatTurnBlock | null;
	  }
	| { kind: "footer"; note: AgentChatTurnNote }
);

const WORKED_NOTE_MIN_MS = 60_000;

/** Null while the turn runs, and for a finished turn with nothing to say. */
function turnNote(turn: AgentChatTurnBlock): AgentChatTurnNote | null {
	if (turn.state === "active") return null;
	const workedMs =
		turn.workedMs !== null && turn.workedMs >= WORKED_NOTE_MIN_MS
			? turn.workedMs
			: null;
	const outcome =
		turn.state === "completed"
			? null
			: {
					state: turn.state,
					...(turn.failureReason ? { failureReason: turn.failureReason } : {}),
				};
	return workedMs === null && outcome === null ? null : { workedMs, outcome };
}

/** Rows the timeline keeps but the transcript never shows. These are a
 * queued input that is not one of the waiting inputs, provider evidence and
 * hidden lifecycle bookkeeping, such as a turn's own lazy session start.
 * Each would otherwise leave an empty band. */
function shownInTranscript({ timeline }: AgentChatProjectedRow): boolean {
	const { body } = timeline.item;
	switch (body.type) {
		case "queued_input":
		case "provider_evidence":
			return false;
		case "lifecycle":
			return presentLifecycleRow(body.state, body.detail).kind !== "hidden";
		default:
			return true;
	}
}

/** A turn can itself be arbitrarily long, so its message and tool segments
 * are windowed one by one. A footer row follows a finished turn only when
 * the turn has something to say. The turn's copy action sits on its last
 * item and copies the complete projected turn. */
export function agentChatTimelineItems(
	transcript: readonly AgentChatTranscriptBlock[],
): AgentChatTimelineItem[] {
	return segmentTranscriptBlocks(transcript).flatMap(
		(entry): AgentChatTimelineItem[] => {
			if (entry.kind === "tools") {
				return [
					{
						kind: "segment",
						key: entry.key,
						segment: entry,
						turn: null,
						closes: true,
					},
				];
			}
			if (entry.block.kind === "row") {
				const { key, row } = entry.block;
				if (!shownInTranscript(row)) return [];
				return [
					{
						kind: "segment",
						key,
						segment: { kind: "single", key, row },
						turn: null,
						closes: true,
					},
				];
			}
			const turn = entry.block;
			const finished = turn.state !== "active";
			const note = turnNote(turn);
			const segments = segmentAgentChatRows(
				turn.rows.filter(shownInTranscript),
			);
			const items = segments.map(
				(segment): AgentChatTimelineItem => ({
					kind: "segment",
					key: segment.key,
					segment,
					turn,
					closes: false,
				}),
			);
			if (note) {
				items.push({
					kind: "footer",
					key: `footer:${turn.key}`,
					note,
					closes: true,
				});
			}
			const last = items[items.length - 1];
			if (!finished || !last) return items;
			last.closes = true;
			if (turn.assistantMarkdown) last.copyText = turn.assistantMarkdown;
			return items;
		},
	);
}

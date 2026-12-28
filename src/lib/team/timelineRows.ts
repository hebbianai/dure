// The rows of a conversation or a thread, in the order they are drawn:
// day lines, the line where the reader's unread messages begin, messages
// grouped by author, and an agent's milestones as compact event rows.
import { type EarlierVersions, messageVersions } from "@/lib/team/messageVersions";
import { knownMilestone } from "@/lib/team/milestoneKinds";
import type {
	PrincipalId,
	TeamMessage,
	TeamMilestone,
} from "@/lib/team/teamModel";

/** Messages by one author this close together share one author line. */
const GROUP_WINDOW_MS = 5 * 60_000;
/** The most repliers a thread summary names. */
const SUMMARY_REPLIERS = 3;

export interface ThreadSummary {
	replies: number;
	lastReplyAtMs?: number;
	/** Who replied, most recent first, each once. */
	repliers: PrincipalId[];
}

export type TimelineRow =
	| { kind: "day"; key: string; dayStartMs: number }
	| { kind: "unread"; key: string }
	/** In a thread, under its root: how many replies follow. */
	| { kind: "replies"; key: string; count: number }
	/** Messages here could not be checked, and are not shown: one line, where
	 * the newest of them would be. */
	| { kind: "missing"; key: string }
	| {
			kind: "message";
			key: string;
			message: TeamMessage;
			/** It continues the author line of the message above it. */
			grouped: boolean;
			thread?: ThreadSummary;
			/** The versions folded under it. */
			versions?: EarlierVersions;
			/** The number of its newest version, where that is another. */
			newer?: number;
	  }
	| { kind: "milestone"; key: string; milestone: TeamMilestone };

type Entry =
	| { at: number; order: number; message: TeamMessage }
	| { at: number; order: number; milestone: TeamMilestone };

/** What a scope shows: a conversation's top-level messages and the
 * milestones of no thread, or one thread's root, replies and milestones. */
export type TimelineScope =
	| { kind: "conversation"; lastReadSeq: number; viewer: PrincipalId }
	| { kind: "thread"; root: number };

function localDayStart(ms: number): number {
	const day = new Date(ms);
	day.setHours(0, 0, 0, 0);
	return day.getTime();
}

function threadSummaries(
	messages: readonly TeamMessage[],
): Map<number, ThreadSummary> {
	const summaries = new Map<number, ThreadSummary>();
	for (const message of messages) {
		if (message.threadRoot === undefined) {
			if (message.replies > 0) {
				summaries.set(message.seq, {
					replies: message.replies,
					repliers: [],
				});
			}
		}
	}
	for (let index = messages.length - 1; index >= 0; index -= 1) {
		const reply = messages[index];
		// A reply the host says was removed names no one, nor says when.
		if (reply.threadRoot === undefined || reply.shownAs === "removed") continue;
		const summary = summaries.get(reply.threadRoot);
		if (!summary) continue;
		summary.lastReplyAtMs ??= reply.createdAtMs;
		if (
			summary.repliers.length < SUMMARY_REPLIERS &&
			!summary.repliers.includes(reply.author)
		) {
			summary.repliers.push(reply.author);
		}
	}
	return summaries;
}

export function timelineRows(
	messages: readonly TeamMessage[],
	milestones: readonly TeamMilestone[],
	scope: TimelineScope,
	/** The number of the newest message not shown in this scope. */
	missing?: number,
): TimelineRow[] {
	const inScope = (threadRoot: number | undefined, seq?: number) =>
		scope.kind === "conversation"
			? threadRoot === undefined
			: threadRoot === scope.root || seq === scope.root;
	const versions = scope.kind === "conversation" ? messageVersions(messages, scope.viewer) : undefined;
	const entries: Entry[] = [];
	for (const [order, message] of messages.entries()) {
		if (inScope(message.threadRoot, message.seq) && !versions?.folded.has(message.seq)) {
			entries.push({ at: message.createdAtMs, order, message });
		}
	}
	for (const [order, milestone] of milestones.entries()) {
		// A newer host's kind is left out here, before it can split a run of
		// messages or start a day line with nothing under it.
		if (knownMilestone(milestone) && inScope(milestone.threadRoot)) {
			entries.push({
				at: milestone.atMs,
				order: messages.length + order,
				milestone,
			});
		}
	}
	// The host stamps messages in sequence order; a milestone goes where
	// its time falls among them, after a message of the same moment.
	entries.sort((a, b) => a.at - b.at || a.order - b.order);
	const summaries =
		scope.kind === "conversation" ? threadSummaries(messages) : undefined;
	const rows: TimelineRow[] = [];
	let day: number | undefined;
	let unreadPlaced = scope.kind === "thread";
	let previous: TeamMessage | undefined;
	// Not where the message has come to show since.
	let missingAt = entries.some((entry) => "message" in entry && entry.message.seq === missing) ? undefined : missing;
	const placeMissing = () => {
		if (missingAt === undefined) return;
		rows.push({ kind: "missing", key: "missing" });
		missingAt = undefined;
		previous = undefined;
	};
	for (const entry of entries) {
		if (missingAt !== undefined && "message" in entry && entry.message.seq > missingAt) placeMissing();
		const entryDay = localDayStart(entry.at);
		const isRoot =
			scope.kind === "thread" && "message" in entry && entry.message.seq === scope.root;
		// A thread opens on its root, not on a day line: a day line marks only
		// a reply on a later day.
		if (isRoot) day = entryDay;
		if (entryDay !== day) {
			day = entryDay;
			rows.push({ kind: "day", key: `day:${entryDay}`, dayStartMs: entryDay });
			previous = undefined;
		}
		if ("milestone" in entry) {
			rows.push({
				kind: "milestone",
				key: `milestone:${entry.milestone.id}`,
				milestone: entry.milestone,
			});
			previous = undefined;
			continue;
		}
		const { message } = entry;
		if (
			!unreadPlaced &&
			scope.kind === "conversation" &&
			message.seq > scope.lastReadSeq &&
			message.author !== scope.viewer
		) {
			unreadPlaced = true;
			rows.push({ kind: "unread", key: "unread" });
			previous = undefined;
		}
		// One the host says was removed names no one: it continues no run.
		const grouped =
			previous !== undefined &&
			message.shownAs !== "removed" &&
			previous.author === message.author &&
			previous.deletedAtMs === undefined &&
			message.ask?.response === undefined &&
			message.createdAtMs - previous.createdAtMs < GROUP_WINDOW_MS;
		const thread = summaries?.get(message.seq);
		const earlier = versions?.under.get(message.seq);
		const newer = versions?.newer.get(message.seq);
		rows.push({
			kind: "message",
			key: `message:${message.seq}`,
			message,
			grouped,
			...(thread ? { thread } : {}),
			...(earlier ? { versions: earlier } : {}),
			...(newer === undefined ? {} : { newer }),
		});
		previous = message;
		if (isRoot) {
			rows.push({ kind: "replies", key: "replies", count: message.replies });
			previous = undefined;
		}
	}
	placeMissing();
	return rows;
}

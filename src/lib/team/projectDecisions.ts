// What the person decided for a project (#2846), as this computer's backend
// keeps it: they keep the answer they gave on a question's card, every agent
// of the project reads the list before it asks, and the person takes one
// away. The backend holds the lists; this holds the last read of each
// project that a view shows, and tells the views when it changes.
import type { TeamRefused } from "@/lib/team/client/contract";
import { type PersonalCalls, reached, UNREADABLE } from "@/lib/team/client/personalTeamClient";
import { count, each, moment, record, text } from "@/lib/team/client/wireReaders";
import type { ConversationId, PrincipalId, TeamMessage, TeamNotice, TeamOutcome } from "@/lib/team/teamModel";

/** One answer the person kept for a project, with the words it answered:
 * they are copied, so a decision outlives its message and its agent. */
export interface TeamDecision {
	/** Never given twice in the workspace, and higher for a newer one. */
	number: number;
	project: string;
	/** The beginning of what was asked, on one line. */
	question: string;
	/** What the person answered on its card, on one line. */
	answer: string;
	/** The agent that asked. */
	askedBy: PrincipalId;
	/** When the person answered. */
	decidedAtMs: number;
	/** The question's message. */
	conversation: ConversationId;
	seq: number;
}

/** A project's list as it was last read, oldest first, and why the last
 * read did not come back, if it didn't: the list before it stays. */
export interface HeldDecisions {
	decisions?: readonly TeamDecision[];
	notice?: TeamNotice;
}

/** A keep the backend took: the decision's number, and the oldest of the
 * project's, when this one pushed it out. */
export interface KeptDecision {
	number: number;
	left?: TeamDecision;
}

export interface ProjectDecisions {
	subscribe(listener: () => void): () => void;
	/** Absent until a read of the project ended. */
	held(project: string): HeldDecisions | undefined;
	/** Reads the project's list once, for a view that shows it. */
	ensure(project: string): void;
	/** Reads the project's list again: what the newest read says stands,
	 * and a read another one started after ends with that one. */
	read(project: string): Promise<void>;
	/** Keeps what the person answered on the card of the question at `seq`
	 * for its project, and reads the list again before it says so. Kept
	 * again, it is the same decision. */
	keep(conversation: ConversationId, seq: number, project: string): Promise<TeamOutcome<KeptDecision>>;
	remove(decision: Pick<TeamDecision, "number" | "project">): Promise<TeamOutcome>;
}

export function readDecision(value: unknown): TeamDecision | undefined {
	const doc = record(value);
	if (!doc) return undefined;
	const { number, project, question, answer, askedBy, decidedAtMs, conversation, seq } = doc;
	if (!count(number) || !text(project) || !text(question) || !text(answer) || !text(askedBy)) return undefined;
	if (!moment(decidedAtMs) || !text(conversation) || !count(seq)) return undefined;
	return { number, project, question, answer, askedBy, decidedAtMs, conversation, seq };
}

/** The core's `{ answer: "decisions", with }`. */
function readDecisions(value: unknown): readonly TeamDecision[] | TeamRefused {
	const doc = record(value);
	return doc?.answer === "decisions" && Array.isArray(doc.with) ? each(doc.with, readDecision) : UNREADABLE;
}

/** The core's `{ reply: "decided", number, left? }`. */
function readDecided(value: unknown): KeptDecision | TeamRefused {
	const doc = record(value);
	if (doc?.reply !== "decided" || !count(doc.number)) return UNREADABLE;
	const left = readDecision(doc.left);
	return { number: doc.number, ...(left ? { left } : {}) };
}

function readDone(value: unknown): object | TeamRefused {
	return record(value)?.reply === "done" ? {} : UNREADABLE;
}

export function createProjectDecisions(calls: Pick<PersonalCalls, "query" | "command">): ProjectDecisions {
	const held = new Map<string, HeldDecisions>();
	/** The newest read of each project: an older one says nothing, and
	 * ends when the newest does, so whoever waits on it sees what stands. */
	const reads = new Map<string, { ticket: number; run: Promise<void> }>();
	const listeners = new Set<() => void>();
	const tell = () => {
		for (const listener of listeners) listener();
	};
	const read = (project: string): Promise<void> => {
		const ticket = (reads.get(project)?.ticket ?? 0) + 1;
		const run = (async () => {
			const answer = await reached(
				() => calls.query({ read: "decisions", project }),
				(doc) => readDecisions(doc.answer),
			);
			const newest = reads.get(project);
			if (newest && newest.ticket !== ticket) return newest.run;
			held.set(
				project,
				"refused" in answer
					? { decisions: held.get(project)?.decisions, notice: answer.refused }
					: { decisions: answer },
			);
			tell();
		})();
		reads.set(project, { ticket, run });
		return run;
	};
	return {
		subscribe(listener) {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		held: (project) => held.get(project),
		ensure(project) {
			if (!reads.has(project)) void read(project);
		},
		read,
		async keep(conversation, seq, project) {
			const kept = await reached(
				() => calls.command({ do: "keep_decision", conversation, seq }),
				(doc) => readDecided(doc.reply),
			);
			if ("refused" in kept) return { taken: false, notice: kept.refused };
			await read(project);
			return { taken: true, ...kept };
		},
		async remove(decision) {
			const done = await reached(
				() => calls.command({ do: "remove_decision", number: decision.number }),
				(doc) => readDone(doc.reply),
			);
			if ("refused" in done) return { taken: false, notice: done.refused };
			// Gone from the list at once; the read after says what stands.
			const before = held.get(decision.project);
			if (before?.decisions) {
				held.set(decision.project, {
					...before,
					decisions: before.decisions.filter((each) => each.number !== decision.number),
				});
				tell();
			}
			void read(decision.project);
			return { taken: true };
		},
	};
}

/** A project's name as the person knows it: its repository's folder, from
 * the Git directory all its worktrees share, or the folder outside Git. */
export function projectName(project: string): string {
	const parts = project.split(/[\\/]/u).filter(Boolean);
	const last = parts[parts.length - 1];
	if (last === undefined) return project;
	if (last === ".git") return parts[parts.length - 2] ?? last;
	return last.length > 4 && last.endsWith(".git") ? last.slice(0, -4) : last;
}

/** The project the newest question among `messages` was asked for. */
export function askedProject(messages: readonly Pick<TeamMessage, "ask">[] | undefined): string | undefined {
	for (let at = (messages?.length ?? 0) - 1; at >= 0; at -= 1) {
		const project = messages?.[at]?.ask?.project;
		if (project) return project;
	}
	return undefined;
}

// Pure, dependency-free shared unfinished-agent copy & wire-validation rules
// used by both Desktop Work and Phone Work (#4859). Keep free of desktop i18n,
// zustand, and Tauri IPC imports so mobile bundles stay isolated.

type SessionUnfinishedTrigger = "stopped" | "ended" | "rested";
type SessionUnfinishedCause = "no_completed_turn" | "cut_off";

interface SessionUnfinishedWorktree {
	readonly uncommittedFiles: number;
	readonly unpushedCommits: number;
	readonly branch?: string;
}

export interface SessionUnfinished {
	readonly episode: string;
	readonly trigger: SessionUnfinishedTrigger;
	readonly worktree?: SessionUnfinishedWorktree;
	readonly cause?: SessionUnfinishedCause;
	readonly lastSentence?: string;
	readonly observedAtMs: number;
	readonly dismissable?: boolean;
}

export interface UnfinishedDetailClause {
	readonly key:
		| "work.unfinished.uncommittedOne"
		| "work.unfinished.uncommittedOther"
		| "work.unfinished.unpushedOne"
		| "work.unfinished.unpushedOther"
		| "work.unfinished.unpushedBranchOne"
		| "work.unfinished.unpushedBranchOther"
		| "work.unfinished.noCompletedTurn"
		| "work.unfinished.cutOff";
	readonly vars?: Readonly<Record<string, string | number>>;
	readonly branch?: string;
}

/** Every semantic locale key used for unfinished-agent notices across desktop and phone. */
export const UNFINISHED_COPY_KEYS = [
	"work.unfinished.ended",
	"work.unfinished.stopped",
	"work.unfinished.uncommittedOne",
	"work.unfinished.uncommittedOther",
	"work.unfinished.unpushedOne",
	"work.unfinished.unpushedOther",
	"work.unfinished.unpushedBranchOne",
	"work.unfinished.unpushedBranchOther",
	"work.unfinished.noCompletedTurn",
	"work.unfinished.cutOff",
	"work.unfinished.goOn",
	"work.unfinished.itsFine",
	"work.unfinished.dismissFailed",
	"agents.chat.recovery.goOnMessage",
] as const;

const VALID_TRIGGERS = new Set<SessionUnfinishedTrigger>([
	"stopped",
	"ended",
	"rested",
]);
const VALID_CAUSES = new Set<SessionUnfinishedCause>([
	"no_completed_turn",
	"cut_off",
]);

function nonNegInt(value: unknown): number | undefined {
	return typeof value === "number" &&
		Number.isSafeInteger(value) &&
		value >= 0
		? value
		: undefined;
}

/** Lenient parser for catalog/wire `SessionUnfinished` entries. Returns
 * undefined for unknown triggers or malformed entries without throwing. */
export function parseSessionUnfinished(
	raw: unknown,
): SessionUnfinished | undefined {
	if (typeof raw !== "object" || raw === null) return undefined;
	const doc = raw as Record<string, unknown>;
	if (typeof doc.episode !== "string" || doc.episode.trim().length === 0) {
		return undefined;
	}
	if (
		typeof doc.trigger !== "string" ||
		!VALID_TRIGGERS.has(doc.trigger as SessionUnfinishedTrigger)
	) {
		return undefined;
	}
	const observedAtMs = nonNegInt(doc.observedAtMs);
	if (observedAtMs === undefined || observedAtMs === 0) return undefined;

	let worktree: SessionUnfinishedWorktree | undefined;
	if (typeof doc.worktree === "object" && doc.worktree !== null) {
		const wt = doc.worktree as Record<string, unknown>;
		const uncommittedFiles = nonNegInt(wt.uncommittedFiles) ?? 0;
		const unpushedCommits = nonNegInt(wt.unpushedCommits) ?? 0;
		if (uncommittedFiles > 0 || unpushedCommits > 0) {
			const branch =
				typeof wt.branch === "string" && wt.branch.trim().length > 0
					? wt.branch.trim()
					: undefined;
			worktree = {
				uncommittedFiles,
				unpushedCommits,
				...(branch ? { branch } : {}),
			};
		}
	}

	const cause =
		typeof doc.cause === "string" &&
		VALID_CAUSES.has(doc.cause as SessionUnfinishedCause)
			? (doc.cause as SessionUnfinishedCause)
			: undefined;

	const lastSentence =
		typeof doc.lastSentence === "string" && doc.lastSentence.trim().length > 0
			? doc.lastSentence.trim()
			: undefined;

	return {
		episode: doc.episode.trim(),
		trigger: doc.trigger as SessionUnfinishedTrigger,
		...(worktree ? { worktree } : {}),
		...(cause ? { cause } : {}),
		...(lastSentence ? { lastSentence } : {}),
		observedAtMs,
		...(doc.dismissable === true ? { dismissable: true } : {}),
	};
}

/** Primary short phrase key: explicit stops say "Stopped without a result";
 * ended and rested agents say "Ended without a result". */
export function unfinishedHeadlineKey(
	trigger: SessionUnfinishedTrigger,
): "work.unfinished.stopped" | "work.unfinished.ended" {
	return trigger === "stopped"
		? "work.unfinished.stopped"
		: "work.unfinished.ended";
}

/** Ordered fact clauses (worktree changes first, else structural cause). */
export function unfinishedDetailClauses(entry: {
	readonly worktree?: SessionUnfinishedWorktree;
	readonly cause?: string;
}): readonly UnfinishedDetailClause[] {
	const worktree = entry.worktree;
	if (worktree) {
		const clauses: UnfinishedDetailClause[] = [];
		if (worktree.uncommittedFiles > 0) {
			clauses.push(
				worktree.uncommittedFiles === 1
					? { key: "work.unfinished.uncommittedOne" }
					: {
							key: "work.unfinished.uncommittedOther",
							vars: { count: worktree.uncommittedFiles },
						},
			);
		}
		if (worktree.unpushedCommits > 0) {
			if (worktree.branch) {
				clauses.push(
					worktree.unpushedCommits === 1
						? {
								key: "work.unfinished.unpushedBranchOne",
								vars: { branch: worktree.branch },
								branch: worktree.branch,
							}
						: {
								key: "work.unfinished.unpushedBranchOther",
								vars: {
									count: worktree.unpushedCommits,
									branch: worktree.branch,
								},
								branch: worktree.branch,
							},
				);
			} else {
				clauses.push(
					worktree.unpushedCommits === 1
						? { key: "work.unfinished.unpushedOne" }
						: {
								key: "work.unfinished.unpushedOther",
								vars: { count: worktree.unpushedCommits },
							},
				);
			}
		}
		if (clauses.length > 0) return clauses;
	}
	if (entry.cause === "no_completed_turn") {
		return [{ key: "work.unfinished.noCompletedTurn" }];
	}
	if (entry.cause === "cut_off") {
		return [{ key: "work.unfinished.cutOff" }];
	}
	return [];
}

/** Splits a branch name into slash-delimited segments so a line break falls
 * only after `/` and each segment between slashes stays whole (#4859). */
export function branchWrapParts(
	branch: string | undefined,
): readonly string[] {
	if (!branch) return [];
	return branch.match(/[^/]+\/?|\//g) ?? [];
}

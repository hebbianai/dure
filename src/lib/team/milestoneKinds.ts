// The milestone kind table (#1286 design v2, section 10): each kind's
// words, how loud its row is, and the fields members may see. A row never
// carries free text; a new kind is a new row here and a producer.
import type { TeamMilestone } from "@/lib/team/teamModel";

/** How a milestone row reads: quiet progress, a person asked for, or a
 * failure. Color is spent only on the last two. */
export type MilestoneTone = "quiet" | "attention" | "danger";

/** Which mark a row draws; the component holds the icons. */
export type MilestoneGlyph =
	| "started"
	| "finished"
	| "input"
	| "approval"
	| "failed"
	| "stopped"
	| "pull_request"
	| "merged";

interface MilestoneKind {
	labelKey: string;
	tone: MilestoneTone;
	glyph: MilestoneGlyph;
	/** The one member-visible field the row shows besides agent and time. */
	field?: "url" | "failure";
}

/** Keyed by the host's word, so a Map: a plain object would answer for
 * `constructor` or `toString` too. */
const KINDS: ReadonlyMap<string, MilestoneKind> = new Map(Object.entries({
	"agent.started": { labelKey: "team.milestone.started", tone: "quiet", glyph: "started" },
	"agent.turn_finished": { labelKey: "team.milestone.turnFinished", tone: "quiet", glyph: "finished" },
	"agent.needs_input": { labelKey: "team.milestone.needsInput", tone: "attention", glyph: "input" },
	"approval.needed": { labelKey: "team.milestone.approvalNeeded", tone: "attention", glyph: "approval" },
	"agent.failed": { labelKey: "team.milestone.failed", tone: "danger", glyph: "failed", field: "failure" },
	"agent.exited": { labelKey: "team.milestone.exited", tone: "quiet", glyph: "stopped" },
	"agent.stopped": { labelKey: "team.milestone.stopped", tone: "quiet", glyph: "stopped" },
	"pr.linked": { labelKey: "team.milestone.prLinked", tone: "quiet", glyph: "pull_request", field: "url" },
	"pr.opened": { labelKey: "team.milestone.prOpened", tone: "quiet", glyph: "pull_request", field: "url" },
	"pr.merged": { labelKey: "team.milestone.prMerged", tone: "quiet", glyph: "merged", field: "url" },
} satisfies Record<string, MilestoneKind>));

/** The failure classes a member may see (a closed list). */
const FAILURES: ReadonlyMap<string, string> = new Map([
	["provider_error", "team.milestone.failure.providerError"],
	["usage_limit", "team.milestone.failure.usageLimit"],
	["signed_out", "team.milestone.failure.signedOut"],
	["start_failed", "team.milestone.failure.startFailed"],
]);

const PULL_REQUEST = /^https:\/\/[A-Za-z0-9.-]+\/[^/\s?#]+\/[^/\s?#]+\/pull\/\d+$/;

export interface MilestonePresentation {
	labelKey: string;
	tone: MilestoneTone;
	glyph: MilestoneGlyph;
	/** A pull request's address, only in its one canonical form. */
	url?: string;
	failureKey?: string;
}

/** Whether this build knows how to show a milestone of `kind`. */
export function knownMilestone(milestone: Pick<TeamMilestone, "kind">): boolean {
	return KINDS.has(milestone.kind);
}

/** How one milestone shows, or nothing for a kind this build does not
 * know: a newer host's kind is left out rather than guessed at. */
export function presentMilestone(
	milestone: TeamMilestone,
): MilestonePresentation | undefined {
	const kind = KINDS.get(milestone.kind);
	if (!kind) return undefined;
	const { labelKey, tone, glyph } = kind;
	const presentation: MilestonePresentation = { labelKey, tone, glyph };
	const url = milestone.fields.url;
	if (kind.field === "url" && url && PULL_REQUEST.test(url)) presentation.url = url;
	if (kind.field === "failure") {
		presentation.failureKey =
			FAILURES.get(milestone.fields.failure ?? "") ?? "team.milestone.failure.other";
	}
	return presentation;
}

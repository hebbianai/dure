// Issue summaries and the lead's claims in the Team scenes of work-side.fixture.tsx.
import type { WorkClaimProgressV1 } from "@/lib/ipc/dureWorkClaims";
import type { Agent } from "@/types";

export const issueTitles: Record<string, string> = {
	409: "Help page for signing in",
	410: "Move the old sign-in tokens",
	412: "Say what went wrong when sign-in fails",
	418: "Start the app faster after signing in",
	419: "Remove sessions nobody can open any more",
	5212: "Refresh expired tokens",
	5213: "Keep sessions after sign-in",
};

export function teamProgress(
	solo: boolean,
	now: number,
	lead: Agent,
	benchRunner: Agent,
	tokenMigration: Agent,
) {
	const jobs: Pick<WorkClaimProgressV1, "issue" | "state" | "owner">[] = [
		{ issue: "5212", state: "no_worker", owner: null },
		{ issue: "5213", state: "waiting_for_room", owner: null },
		{ issue: "418", state: "running", owner: benchRunner.id },
		{ issue: "410", state: "in_review", owner: tokenMigration.id },
		{ issue: "5216", state: "merged", owner: null },
		{ issue: "5217", state: "released", owner: null },
		{ issue: "5218", state: "unknown", owner: null },
	];
	const items = (solo ? jobs.slice(0, 1) : jobs).map((job, index): WorkClaimProgressV1 => ({
		...job,
		repository: "/Users/dev/dure/.git",
		lead: lead.id,
		claimedAtMs: now + index,
		evidence: job.state === "released" ? [{ kind: "release", tag: "v0.3.99" }] : [],
	}));
	return { agents: solo ? [lead] : [lead, tokenMigration, benchRunner], items };
}

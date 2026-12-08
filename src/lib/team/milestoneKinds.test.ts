import { describe, expect, it } from "vitest";
import { presentMilestone } from "@/lib/team/milestoneKinds";
import type { TeamMilestone } from "@/lib/team/teamModel";
import { en } from "@/locales/en";

const milestone = (kind: string, fields: Record<string, string> = {}): TeamMilestone => ({
	id: kind,
	agent: "theo",
	kind,
	atMs: 0,
	evidence: "observed",
	conversation: "c1",
	fields,
});

describe("presentMilestone", () => {
	it("shows a pull request only in its canonical form", () => {
		expect(
			presentMilestone(milestone("pr.linked", { url: "https://github.com/o/r/pull/12" }))?.url,
		).toBe("https://github.com/o/r/pull/12");
		for (const url of [
			"https://github.com/o/r/pull/12?x=1",
			"https://github.com/o/r/pull/12#top",
			"http://github.com/o/r/pull/12",
			"javascript:alert(1)",
		]) {
			expect(presentMilestone(milestone("pr.linked", { url }))?.url, url).toBeUndefined();
		}
	});

	it("names a failure from the closed list, and nothing else of it", () => {
		expect(presentMilestone(milestone("agent.failed", { failure: "usage_limit" }))).toMatchObject({
			tone: "danger",
			failureKey: "team.milestone.failure.usageLimit",
		});
		expect(
			presentMilestone(milestone("agent.failed", { failure: "rm -rf said no" }))?.failureKey,
		).toBe("team.milestone.failure.other");
	});

	it("leaves out a kind this build does not know, built-in names included", () => {
		for (const kind of ["agent.dreamed", "constructor", "toString", "__proto__"]) {
			expect(presentMilestone(milestone(kind)), kind).toBeUndefined();
		}
		expect(presentMilestone(milestone("agent.failed", { failure: "constructor" }))?.failureKey).toBe(
			"team.milestone.failure.other",
		);
	});

	it("has words for every kind", () => {
		for (const kind of [
			"agent.started",
			"agent.turn_finished",
			"agent.needs_input",
			"approval.needed",
			"agent.failed",
			"agent.exited",
			"agent.stopped",
			"pr.linked",
			"pr.opened",
			"pr.merged",
		]) {
			const shown = presentMilestone(milestone(kind));
			expect(shown && en[shown.labelKey], kind).toBeTruthy();
		}
	});
});

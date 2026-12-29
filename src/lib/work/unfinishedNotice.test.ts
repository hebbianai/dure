import { beforeAll, describe, expect, it } from "vitest";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import type { AgentUnfinishedV1 } from "@/lib/ipc/dureAgentUnfinished";
import { workRowUnfinishedKey } from "@/lib/work/unfinishedKey";
import {
	agentNowAllowsUnfinished,
	claimNotice,
	branchWrapParts,
	displayStateAllowsUnfinished,
	rowNowAllowsUnfinished,
	unfinishedBarParts,
	unfinishedRowLine,
} from "@/lib/work/unfinishedNotice";
import type { WorkConversationRow } from "@/lib/work/conversationList";

function entry(overrides: Partial<AgentUnfinishedV1> = {}): AgentUnfinishedV1 {
	return {
		agentId: "agent-1",
		episode: "rest:term:ep1:1",
		trigger: "ended",
		observedAtMs: 1_700_000_000_000,
		...overrides,
	};
}

describe("unfinishedNotice", () => {
	beforeAll(async () => {
		await ensureLangLoaded("en");
		setLang("en");
	});

	it("keeps list punctuation with its issue when a line wraps after a link", () => {
		const claims = ["8", "9", "10"].map((issue) => ({
			repository: "/repo/.git", issue, lead: "lead", owner: null, state: "no_worker",
			claimedAtMs: 1, evidence: [],
		} as const));
		const notice = claimNotice(claims);
		expect(notice?.parts[0]).toMatchObject({ label: "#8", punctuation: "," });
		expect(notice?.parts[1].before).toBe(" ");
	});

	it("names only the highest priority reason, even when one claim has both kinds of evidence", () => {
		const claim = {
			repository: "/repo/.git", issue: "9", lead: "lead", owner: null, state: "no_worker",
			claimedAtMs: 1, evidence: [{ kind: "queued_start", interrupted: true }],
		} as const;
		expect(claimNotice([claim, { ...claim, issue: "12" }])?.text)
			.toBe("The starts for #9 and #12 were interrupted");
		expect(claimNotice([claim, { ...claim, issue: "12", evidence: [] }])?.text)
			.toBe("The start for #9 was interrupted");
		const ended = { kind: "run", agentId: "worker", status: "ended" } as const;
		expect(claimNotice([claim, { ...claim, issue: "12", evidence: [...claim.evidence, ended] }])?.text)
			.toBe("The agent on #12 ended before it delivered");
		expect(claimNotice([{ ...claim, state: "unknown" }])).toBeUndefined();
	});

	it.each([
		[[], "Nobody is working on #5212 and #5230 yet", "Nobody is working on #5212, #5230 and 2 more yet"],
		[[{ kind: "queued_start", interrupted: true }], "The starts for #5212 and #5230 were interrupted", "The starts for #5212, #5230 and 2 more were interrupted"],
		[[{ kind: "run", agentId: "worker", status: "ended" }], "The agents on #5212 and #5230 ended before they delivered", "The agents on #5212, #5230 and 2 more ended before they delivered"],
	] as const)("names at most two issues for %j and counts the rest without linking them", (evidence, two, four) => {
		const claims = ["5212", "5230", "5213", "5214"].map((issue, claimedAtMs) => ({
			repository: "/repo/.git", issue, lead: "lead", owner: null, state: "no_worker",
			claimedAtMs, evidence,
		} as const));
		expect(claimNotice(claims.slice(0, 2))?.text).toBe(two);
		expect(claimNotice(claims.slice(0, 3))?.text).toBe(four.replace("2 more", "1 more"));
		const notice = claimNotice(claims);
		expect(notice?.text).toBe(four);
		expect(notice?.parts.map(({ label }) => label)).toEqual(["#5212", "#5230"]);
	});

	it("formats stopped and ended rows with singular and plural worktree facts", () => {
		expect(
			unfinishedRowLine(
				entry({
					trigger: "stopped",
					worktree: { uncommittedFiles: 4, unpushedCommits: 0 },
				}),
			),
		).toBe("Stopped without a result · 4 changed files not committed");

		expect(
			unfinishedRowLine(
				entry({
					trigger: "rested",
					worktree: {
						uncommittedFiles: 1,
						unpushedCommits: 2,
						branch: "agent/auth",
					},
				}),
			),
		).toBe(
			"Ended without a result · 1 changed file not committed · 2 commits not pushed on agent/auth",
		);

		expect(
			unfinishedRowLine(
				entry({
					trigger: "ended",
					worktree: { uncommittedFiles: 0, unpushedCommits: 1 },
				}),
			),
		).toBe("Ended without a result · 1 commit not pushed");
	});

	it("falls back to structural cause detail when worktree is clean", () => {
		expect(
			unfinishedRowLine(
				entry({ trigger: "ended", cause: "no_completed_turn" }),
			),
		).toBe("Ended without a result · no completed turn");

		expect(
			unfinishedRowLine(entry({ trigger: "ended", cause: "cut_off" })),
		).toBe("Ended without a result · cut off");

		expect(unfinishedRowLine(entry({ trigger: "ended", cause: "error" }))).toBe(
			"Ended without a result",
		);
	});

	it("extracts structured bar parts including lastSentence", () => {
		expect(
			unfinishedBarParts(
				entry({
					trigger: "stopped",
					worktree: {
						uncommittedFiles: 0,
						unpushedCommits: 1,
						branch: "agent/fix",
					},
					lastSentence: "Ran out of context before pushing.",
				}),
			),
		).toEqual({
			headline: "Stopped without a result",
			detail: "1 commit not pushed on agent/fix",
			lastSentence: "Ran out of context before pushing.",
		});
	});

	it("resolves backend-qualified keys for listed and unlisted direct rows", () => {
		const listedRow = {
			key: "local agent-1",
			waits: false,
			agent: {
				id: "agent-1",
				profile: "ssh-box",
				name: "alpha",
				session: "live",
			},
		} as unknown as WorkConversationRow;
		expect(workRowUnfinishedKey(listedRow)).toBe("ssh-box:agent-1");

		const unlistedDirectRow = {
			key: "ssh-box dm-1",
			waits: false,
			direct: {
				kind: "dm",
				source: { profile: "ssh-box" },
				with: [
					{ kind: "agent", agentId: "agent-unlisted", here: true, name: "u" },
				],
			},
		} as unknown as WorkConversationRow;
		expect(workRowUnfinishedKey(unlistedDirectRow)).toBe(
			"ssh-box:agent-unlisted",
		);
	});

	it("centralizes quiet-state precedence across displayState, rowAgentNow, and agentNow", () => {
		expect(displayStateAllowsUnfinished("exited")).toBe(true);
		expect(displayStateAllowsUnfinished("waiting")).toBe(true);
		expect(displayStateAllowsUnfinished("working")).toBe(false);
		expect(displayStateAllowsUnfinished("unknown")).toBe(false);
		expect(displayStateAllowsUnfinished("error")).toBe(false);
		expect(displayStateAllowsUnfinished("limit")).toBe(false);
		expect(displayStateAllowsUnfinished("signedOut")).toBe(false);
		expect(displayStateAllowsUnfinished("blocked")).toBe(false);
		expect(displayStateAllowsUnfinished("input")).toBe(false);

		// Unreached, awaiting first start, unobserved unknown, or failure-rest never show unfinished on rows.
		expect(
			rowNowAllowsUnfinished(undefined, {
				session: "unreached",
				awaitingFirstStart: true,
			}),
		).toBe(false);
		expect(
			rowNowAllowsUnfinished(undefined, {
				session: "live",
				displayState: "unknown",
			}),
		).toBe(false);
		expect(
			rowNowAllowsUnfinished(
				{ kind: "unreached", messageWaits: false, inPlace: true },
				{ session: "unreached" },
			),
		).toBe(false);
		expect(
			rowNowAllowsUnfinished(
				{
					kind: "notRunning",
					messageWaits: false,
					inPlace: true,
					restsAfterFailure: true,
				},
				{ session: "ended", displayState: "exited" },
			),
		).toBe(false);
		expect(
			rowNowAllowsUnfinished(
				{ kind: "notRunning", messageWaits: false, inPlace: true },
				{ session: "ended", displayState: "exited" },
			),
		).toBe(true);

		// Unreachable ("unknown"), departed, sign-in, or failure-rest never hide behind WorkUnfinishedBar.
		expect(
			agentNowAllowsUnfinished(
				{ kind: "away", display: "unknown" },
				{ departed: false },
			),
		).toBe(false);
		expect(
			agentNowAllowsUnfinished(undefined, { departed: true }),
		).toBe(false);
		expect(
			agentNowAllowsUnfinished(
				{ kind: "away", display: "exited" },
				{ needsSignIn: true },
			),
		).toBe(false);
		expect(
			agentNowAllowsUnfinished(
				{ kind: "away", display: "exited" },
				{ departed: false, needsSignIn: false, restingAfterFailure: false },
			),
		).toBe(true);
	});

	it("splits branch names only after slashes for whole-segment wrapping", () => {
		expect(branchWrapParts(undefined)).toEqual([]);
		expect(branchWrapParts("")).toEqual([]);
		expect(branchWrapParts("auth-refresh")).toEqual(["auth-refresh"]);
		expect(branchWrapParts("agent/auth-refresh")).toEqual([
			"agent/",
			"auth-refresh",
		]);
		expect(branchWrapParts("feat/team/auth-refresh")).toEqual([
			"feat/",
			"team/",
			"auth-refresh",
		]);
	});
});

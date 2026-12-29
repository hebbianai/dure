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

	it("uses the specific reason only when all unstaffed issues share it", () => {
		const claim = {
			repository: "/repo/.git", issue: "9", lead: "lead", owner: null, state: "no_worker",
			claimedAtMs: 1, evidence: [{ kind: "queued_start", interrupted: true }],
		} as const;
		expect(claimNotice([claim, { ...claim, issue: "12" }])?.text)
			.toBe("The starts for #9 and #12 were interrupted");
		expect(claimNotice([claim, { ...claim, issue: "12", evidence: [] }])?.text)
			.toBe("Nobody is working on #9 and #12 yet");
		expect(claimNotice([{ ...claim, state: "unknown" }])).toBeUndefined();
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

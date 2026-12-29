import { beforeAll, describe, expect, it } from "vitest";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import type { AgentUnfinishedV1 } from "@/lib/ipc/dureAgentUnfinished";
import {
	unfinishedBarParts,
	unfinishedRowLine,
	workRowUnfinishedKey,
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
});

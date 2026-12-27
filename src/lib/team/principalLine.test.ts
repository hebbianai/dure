import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import { avatarTint, teamPrincipalLine } from "@/lib/team/principalLine";
import type { TeamPrincipal } from "@/lib/team/teamModel";

describe("avatarTint", () => {
	it("gives one person the same tint every time, and people different ones", () => {
		expect(avatarTint("p-mina")).toBe(avatarTint("p-mina"));
		const tints = new Set(
			["p-mina", "p-ray", "p-ana", "p-theo", "p-1", "p-2", "p-3", "p-4"].map(avatarTint),
		);
		expect(tints.size).toBeGreaterThan(3);
		for (const tint of tints) expect(tint).toBeGreaterThanOrEqual(0);
		for (const tint of tints) expect(tint).toBeLessThan(10);
	});
});

describe("teamPrincipalLine", () => {
	const mina: TeamPrincipal = { kind: "person", id: "p-mina", name: "Mina", handle: "mina" };
	const snapshot = { viewer: "p-mina", directory: new Map([["p-mina", mina]]) };
	const agent = (owner: string): TeamPrincipal => ({ kind: "agent", id: `a-${owner}`, name: "Docs", handle: "docs", owner });

	it("says whose agent it is, and nothing where every agent is the person's own", () => {
		expect(teamPrincipalLine(snapshot, agent("p-mina"))).toBe(t("team.agent.yours"));
		expect(teamPrincipalLine(snapshot, agent("p-mina"), { personal: false })).toBe(t("team.agent.yours"));
		expect(teamPrincipalLine(snapshot, agent("p-mina"), { personal: true })).toBeUndefined();
		expect(teamPrincipalLine(snapshot, agent("p-ray"))).toBe(t("team.agent.of", { owner: t("team.someone") }));
		expect(teamPrincipalLine(snapshot, mina, { personal: true })).toBeUndefined();
	});
});

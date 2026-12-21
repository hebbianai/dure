import { describe, expect, it } from "vitest";
import { retainedNewAgentFolder, sameAgentRemovalPreview } from "@/lib/agents/agentRemovalPreview";
import { agentFixture } from "@/test/agentFixtures";

describe("Agent removal preview", () => {
    it("names only a retained owned folder, including paths on another platform", () => {
        const path = "/Users/person/Dure/Agents/release-notes-1a2b3c4d";
        expect(retainedNewAgentFolder(path, false)).toBe(path);
        expect(retainedNewAgentFolder(path, true)).toBeUndefined();
        expect(retainedNewAgentFolder("/project/agent", false)).toBeUndefined();
        expect(retainedNewAgentFolder("/home/person/Dure/Agents/../project", false)).toBeUndefined();
        const windows = "C:\\Users\\person\\Dure\\Agents\\release-notes-1a2b3c4d";
        expect(retainedNewAgentFolder(windows, false)).toBe(windows);
    });
	it("accepts already-absent cleanup but reconfirms expansion back to disk deletion", () => {
		const preview = {
			agents: [agentFixture()],
			worktree: { kind: "local" as const, repo: "/repo", wtPath: "/repo/agent" },
		};
		const absent = { ...preview, worktreeAlreadyAbsent: true };
		expect(sameAgentRemovalPreview(preview, absent)).toBe(true);
		expect(sameAgentRemovalPreview(absent, preview)).toBe(false);
	});
	it("requires confirmation again when the worktree plan changes", () => {
		const agent = agentFixture({ worktreePath: "/repo/.worktrees/agent" });
		const preview = {
			agents: [agent],
			worktree: {
				kind: "local" as const,
				repo: "/repo",
				wtPath: agent.worktreePath,
			},
		};

		expect(
			sameAgentRemovalPreview(preview, {
				...preview,
				worktree: { ...preview.worktree, repo: "/replacement" },
			}),
		).toBe(false);
	});
});

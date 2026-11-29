import { describe, expect, it } from "vitest";
import { TREE_FOLDS, treeFoldOf } from "@/lib/agents/relations/endedFold";
import { buildAgentRelations } from "@/lib/agents/relations/agentRelations";

/** lead › worker › helper, and a lone agent. */
const relations = buildAgentRelations(
	["lead", "worker", "helper", "lone"],
	[
		{ child: "worker", manager: "lead", source: "computer_reported" },
		{ child: "helper", manager: "worker", source: "computer_reported" },
	],
);
const ALL = ["lead", "worker", "helper", "lone"];
const none = new Set<string>();
const sets = (patch: { ended?: string[]; idle?: string[]; news?: string[] }) => ({
	ended: new Set(patch.ended),
	idle: new Set(patch.idle),
	news: new Set(patch.news),
});

describe("treeFoldOf", () => {
	it("folds a tree under Ended only when every agent in it ended", () => {
		const ended = sets({ ended: ALL });
		expect(treeFoldOf(relations, "lead", ended)).toBe("ended");
		expect(treeFoldOf(relations, "lone", ended)).toBe("ended");

		const helperLive = sets({ ended: ["lead", "worker", "lone"] });
		expect(treeFoldOf(relations, "lead", helperLive)).toBeUndefined();
		// Below its manager, an ended worker's own subtree still decides alone.
		expect(treeFoldOf(relations, "worker", helperLive)).toBeUndefined();
		expect(treeFoldOf(relations, "lone", helperLive)).toBe("ended");
	});

	it("folds a tree under Idle when every agent in it is idle", () => {
		const idle = sets({ idle: ["lead", "worker", "helper"] });
		expect(treeFoldOf(relations, "lead", idle)).toBe("idle");
		expect(treeFoldOf(relations, "lone", idle)).toBeUndefined();
		// A worker that ended under an idle lead rests too: the tree is idle.
		expect(
			treeFoldOf(relations, "lead", sets({ idle: ["lead", "worker", "helper"], ended: ["helper"] })),
		).toBe("idle");
	});

	it("asks Ended first, since a tree that ended is idle too", () => {
		expect(treeFoldOf(relations, "lead", sets({ ended: ALL, idle: ALL }))).toBe("ended");
	});

	it("keeps a tree open while anything in it is news", () => {
		for (const news of ["helper", "lead"]) {
			expect(treeFoldOf(relations, "lead", sets({ ended: ALL, idle: ALL, news: [news] })))
				.toBeUndefined();
		}
	});

	it("never folds an agent that is neither ended nor idle", () => {
		expect(treeFoldOf(relations, "lone", { ended: none, idle: none, news: none }))
			.toBeUndefined();
	});

	it("ends on a malformed forest that loops", () => {
		const loop = { managedBy: (node: string) => (node === "a" ? ["b"] : ["a"]) };
		expect(treeFoldOf(loop, "a", sets({ ended: ["a", "b"] }))).toBe("ended");
		expect(treeFoldOf(loop, "a", sets({ idle: ["a"] }))).toBeUndefined();
	});

	it("lists Idle before Ended, the order a group's folds follow its rows", () => {
		expect(TREE_FOLDS).toEqual(["idle", "ended"]);
	});
});

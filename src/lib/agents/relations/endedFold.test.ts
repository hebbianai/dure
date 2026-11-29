import { describe, expect, it } from "vitest";
import { foldsAsEnded } from "@/lib/agents/relations/endedFold";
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

describe("foldsAsEnded", () => {
	it("folds a tree only when every agent in it ended", () => {
		const facts = { ended: new Set(ALL), news: new Set<string>() };
		expect(foldsAsEnded(relations, "lead", facts)).toBe(true);
		expect(foldsAsEnded(relations, "lone", facts)).toBe(true);

		const helperLive = { ended: new Set(["lead", "worker", "lone"]), news: new Set<string>() };
		expect(foldsAsEnded(relations, "lead", helperLive)).toBe(false);
		// Below its manager, an ended worker's own subtree still decides alone.
		expect(foldsAsEnded(relations, "worker", helperLive)).toBe(false);
		expect(foldsAsEnded(relations, "lone", helperLive)).toBe(true);
	});

	it("keeps a tree open while anything in it is news", () => {
		const ended = new Set(ALL);
		expect(foldsAsEnded(relations, "lead", { ended, news: new Set(["helper"]) })).toBe(false);
		expect(foldsAsEnded(relations, "lead", { ended, news: new Set(["lead"]) })).toBe(false);
	});

	it("never folds an agent whose state is unknown", () => {
		expect(foldsAsEnded(relations, "lone", { ended: new Set(), news: new Set() })).toBe(false);
	});

	it("ends on a malformed forest that loops", () => {
		const loop = { managedBy: (node: string) => (node === "a" ? ["b"] : ["a"]) };
		expect(foldsAsEnded(loop, "a", { ended: new Set(["a", "b"]), news: new Set() })).toBe(true);
	});
});

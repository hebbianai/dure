import { describe, expect, it } from "vitest";
import {
	draftMentions,
	insertMention,
	matchMentionCandidates,
	mentionQueryAt,
} from "@/lib/team/mentionQuery";
import type { TeamPrincipal } from "@/lib/team/teamModel";

const people: TeamPrincipal[] = [
	{ kind: "person", id: "p-mina", name: "Mina Park", handle: "mina" },
	{ kind: "person", id: "p-ray", name: "Ray Kim", handle: "ray" },
	{ kind: "agent", id: "a-theo", name: "Theo", handle: "theo", owner: "p-mina" },
	{ kind: "agent", id: "a-review", name: "Reviewer", handle: "mina-review", owner: "p-mina" },
];

describe("mentionQueryAt", () => {
	it.each([
		["hi @mi", 6, { start: 3, end: 6, query: "mi" }],
		["@", 1, { start: 0, end: 1, query: "" }],
		["(@theo", 6, { start: 1, end: 6, query: "theo" }],
	])("%s at %s", (text, caret, expected) => {
		expect(mentionQueryAt(text, caret)).toEqual(expected);
	});

	it.each([
		["mail@exa", 8],
		["@@th", 4],
		["@theo ", 6],
		["@theo x", 3 + 4],
	])("no mention in %s at %s", (text, caret) => {
		expect(mentionQueryAt(text, caret)).toBeUndefined();
	});
});

describe("matchMentionCandidates", () => {
	it("ranks a handle start, then a name word start, then a part", () => {
		expect(matchMentionCandidates(people, "mi").map((each) => each.handle)).toEqual([
			"mina",
			"mina-review",
		]);
		expect(matchMentionCandidates(people, "kim").map((each) => each.handle)).toEqual(["ray"]);
		expect(matchMentionCandidates(people, "view").map((each) => each.handle)).toEqual([
			"mina-review",
		]);
		expect(matchMentionCandidates(people, "", 2)).toHaveLength(2);
	});
});

describe("insertMention and draftMentions", () => {
	it("writes the chosen handle and sends only what is still written", () => {
		const query = mentionQueryAt("ask @th about it", 7);
		expect(query).toBeDefined();
		const inserted = insertMention("ask @th about it", query!, "theo");
		expect(inserted).toEqual({ text: "ask @theo  about it", caret: 10 });
		expect(draftMentions(inserted.text, [people[2], people[0]])).toEqual(["a-theo"]);
		expect(draftMentions("`@theo` is code", [people[2]])).toEqual([]);
		expect(draftMentions("> @theo in a quote", [people[2]])).toEqual(["a-theo"]);
	});
});

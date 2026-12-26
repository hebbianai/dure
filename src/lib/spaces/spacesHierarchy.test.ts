import { describe, expect, it } from "vitest";
import { groupSpacePanes, orderDesktopsWithPopouts } from "./spacesHierarchy";

describe("orderDesktopsWithPopouts", () => {
	it("nests popouts after their origin and trails orphaned ones", () => {
		const desktops = [
			{ id: "p-orphan", kind: "popout" as const, originSpaceId: "gone" },
			{ id: "one" },
			{ id: "two" },
			{ id: "p-one", kind: "popout" as const, originSpaceId: "one" },
		];
		expect(orderDesktopsWithPopouts(desktops).map((d) => d.id)).toEqual([
			"one",
			"p-one",
			"two",
			"p-orphan",
		]);
	});
});

it("partitions pins per Space and excludes folded rows from range selection", () => {
	const spaces = [
		{ id: "a", name: "One" },
		{ id: "b", name: "Two" },
	];
	const rows = ["x", "y", "z", "q", "r"].map((key, i) => ({
		desktopId: i === 4 ? "b" : "a",
		key,
		pinned: i % 2 === 1,
		title: key,
		detail: "",
		projectName: "",
		provider: null,
		cwd: "/src",
	}));
	expect(groupSpacePanes(spaces, rows, "", { b: true }).selectionOrder).toEqual(
		["y", "q", "x", "z"],
	);
	expect(groupSpacePanes(spaces, rows, "two", {}).selectionOrder).toEqual([
		"r",
	]);
	expect(groupSpacePanes(spaces, rows, "src", {}).selectionOrder).toEqual([
		"y",
		"q",
		"x",
		"z",
		"r",
	]);
});

it("counts all waiting panes once even when search and a fold hide them", () => {
	const base = { desktopId: "a", projectName: "", provider: null, cwd: "", detail: "" };
	const rows = [
		{ ...base, key: "a", title: "Match" },
		{ ...base, key: "b", title: "Input", needsPerson: "input" as const, programStatusKind: "permission" },
		{ ...base, key: "c", title: "Ended", needsPerson: "unexpected_exit" as const },
		{ ...base, key: "d", title: "Approval", programStatusKind: "permission" },
	];
	const list = groupSpacePanes([{ id: "a", name: "One" }], rows, "match", { a: true });
	expect(list.selectionOrder).toEqual([]);
	expect(list.groups[0]).toMatchObject({ spaces: [rows[0]], attentionCount: 2, programStatusCount: 1 });
});

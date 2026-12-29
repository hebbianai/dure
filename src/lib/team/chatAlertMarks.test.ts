import { describe, expect, it } from "vitest";
import {
	createJudgedMarks,
	pruneAlertMarks,
	readAlertMarks,
	writeAlertMarks,
} from "@/lib/team/chatAlertMarks";

function memoryStorage() {
	const items = new Map<string, string>();
	return {
		items,
		get length() {
			return items.size;
		},
		key: (index: number) => [...items.keys()][index] ?? null,
		getItem: (key: string) => items.get(key) ?? null,
		setItem: (key: string, value: string) => void items.set(key, value),
		removeItem: (key: string) => void items.delete(key),
	};
}

const marks = (...entries: [string, number][]) => new Map(entries);

describe("alert marks", () => {
	it("keeps a workspace's marks for the conversations it lists, and reads them back", () => {
		const storage = memoryStorage();
		const place = { storage, channel: "stable" };
		expect(readAlertMarks("studio", place)).toBeUndefined();
		writeAlertMarks(
			"studio",
			{
				marks: marks(["dm-ray", 4], ["design", 9], ["gone", 2]),
			},
			["dm-ray", "design"],
			place,
		);
		expect(readAlertMarks("studio", place)).toEqual({
			marks: marks(["dm-ray", 4], ["design", 9]),
			alerted: [],
		});
		// A conversation no longer listed goes; one kept higher stays.
		writeAlertMarks(
			"studio",
			{ marks: marks(["dm-ray", 3]) },
			["dm-ray"],
			place,
		);
		expect(readAlertMarks("studio", place)?.marks).toEqual(
			marks(["dm-ray", 4]),
		);
	});

	it("keeps what alerted above the marks, bounded, and lets go what a mark passed", () => {
		const storage = memoryStorage();
		const place = { storage, channel: "stable" };
		// Nothing kept yet: alerted messages alone keep nothing, a first run.
		writeAlertMarks(
			"studio",
			{ alerted: [{ conversation: "dm-ray", seq: 7 }] },
			["dm-ray"],
			place,
		);
		expect(readAlertMarks("studio", place)).toBeUndefined();
		writeAlertMarks(
			"studio",
			{ marks: marks(["dm-ray", 4]) },
			["dm-ray"],
			place,
		);
		writeAlertMarks(
			"studio",
			{
				alerted: [
					{ conversation: "dm-ray", seq: 6 },
					{ conversation: "dm-ray", seq: 6 },
					{ conversation: "dm-ray", seq: 3 },
					{ conversation: "dm-new", seq: 2 },
				],
			},
			[],
			place,
		);
		expect(readAlertMarks("studio", place)).toEqual({
			marks: marks(["dm-ray", 4]),
			alerted: [
				{ conversation: "dm-ray", seq: 6 },
				{ conversation: "dm-new", seq: 2 },
			],
		});
		writeAlertMarks(
			"studio",
			{ marks: marks(["dm-ray", 6]) },
			["dm-ray"],
			place,
		);
		expect(readAlertMarks("studio", place)?.alerted).toEqual([
			{ conversation: "dm-new", seq: 2 },
		]);
		writeAlertMarks(
			"studio",
			{
				alerted: Array.from({ length: 150 }, (_, index) => ({
					conversation: "dm-ray",
					seq: 7 + index,
				})),
			},
			[],
			place,
		);
		const alerted = readAlertMarks("studio", place)?.alerted ?? [];
		expect(alerted).toHaveLength(100);
		expect(alerted[alerted.length - 1]).toEqual({
			conversation: "dm-ray",
			seq: 156,
		});
	});

	it("reads nothing, as on a first run, when the marks are cleared or not readable", () => {
		const storage = memoryStorage();
		const place = { storage, channel: "stable" };
		writeAlertMarks(
			"studio",
			{ marks: marks(["dm-ray", 4]) },
			["dm-ray"],
			place,
		);
		storage.items.clear();
		expect(readAlertMarks("studio", place)).toBeUndefined();
		for (const kept of [
			"{",
			"[]",
			"3",
			'{"dm-ray":4}',
			'{"marks":{"dm-ray":-1},"alerted":[]}',
			'{"marks":{"dm-ray":"4"},"alerted":[]}',
			'{"marks":{},"alerted":[["dm-ray"]]}',
			'{"marks":{}}',
		]) {
			storage.items.set("dure.team.alertMarks.v1:stable:studio", kept);
			expect(readAlertMarks("studio", place)).toBeUndefined();
		}
		const failing = {
			...storage,
			getItem: () => {
				throw new Error("storage off");
			},
		};
		expect(readAlertMarks("studio", { storage: failing })).toBeUndefined();
	});

	it("keeps each app channel's marks apart", () => {
		const storage = memoryStorage();
		writeAlertMarks("studio", { marks: marks(["dm-ray", 4]) }, ["dm-ray"], {
			storage,
			channel: "stable",
		});
		writeAlertMarks("studio", { marks: marks(["dm-ray", 9]) }, ["dm-ray"], {
			storage,
			channel: "dev",
		});
		expect(
			readAlertMarks("studio", { storage, channel: "stable" })?.marks,
		).toEqual(marks(["dm-ray", 4]));
		pruneAlertMarks(new Set(), { storage, channel: "dev" });
		expect(
			readAlertMarks("studio", { storage, channel: "dev" }),
		).toBeUndefined();
		expect(
			readAlertMarks("studio", { storage, channel: "stable" })?.marks,
		).toEqual(marks(["dm-ray", 4]));
	});

	it("lets go the marks of workspaces this computer left", () => {
		const storage = memoryStorage();
		const place = { storage, channel: "stable" };
		storage.items.set("other-key", "kept");
		writeAlertMarks(
			"studio",
			{ marks: marks(["dm-ray", 4]) },
			["dm-ray"],
			place,
		);
		writeAlertMarks(
			"lab",
			{ marks: marks(["general", 2]) },
			["general"],
			place,
		);
		pruneAlertMarks(new Set(["studio"]), place);
		expect(readAlertMarks("studio", place)?.marks).toEqual(
			marks(["dm-ray", 4]),
		);
		expect(readAlertMarks("lab", place)).toBeUndefined();
		expect(storage.items.get("other-key")).toBe("kept");
	});

	it("skips storage.setItem when serialized marks are unchanged", () => {
		const storage = memoryStorage();
		let writes = 0;
		const counted = {
			...storage,
			setItem: (key: string, value: string) => {
				writes += 1;
				storage.setItem(key, value);
			},
		};
		const place = { storage: counted, channel: "stable" };
		writeAlertMarks("studio", { marks: marks(["dm-ray", 4]) }, ["dm-ray"], place);
		expect(writes).toBe(1);
		// Re-writing identical or lower marks writes nothing.
		writeAlertMarks("studio", { marks: marks(["dm-ray", 4]) }, ["dm-ray"], place);
		writeAlertMarks("studio", { marks: marks(["dm-ray", 2]) }, ["dm-ray"], place);
		expect(writes).toBe(1);
		// Advancing a mark writes once more.
		writeAlertMarks("studio", { marks: marks(["dm-ray", 5]) }, ["dm-ray"], place);
		expect(writes).toBe(2);
	});
});

describe("createJudgedMarks", () => {
	it("keeps each mark below what waits, and below where an unread conversation is held", () => {
		const judged = createJudgedMarks();
		judged.judged("studio", "dm-ray", 9);
		judged.judged("studio", "design", 9);
		judged.judged("studio", "dm-zoe", 9);
		judged.hold("studio", marks(["design", 3]));
		expect(
			judged.marks("studio", [
				{ conversation: "dm-ray", seq: 7 },
				{ conversation: "dm-ray", seq: 5 },
			]),
		).toEqual(marks(["dm-ray", 4], ["design", 3], ["dm-zoe", 9]));
		// Let go undecided: back below it. A later catch-up holds anew.
		judged.undecided("studio", "dm-zoe", 6);
		judged.hold("studio", new Map());
		expect(judged.marks("studio", [])).toEqual(
			marks(["dm-ray", 9], ["design", 9], ["dm-zoe", 5]),
		);
		expect(judged.marks("lab", [])).toEqual(new Map());
	});
});

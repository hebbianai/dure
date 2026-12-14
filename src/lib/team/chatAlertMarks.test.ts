import { describe, expect, it } from "vitest";
import {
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

describe("alert marks", () => {
	it("keeps a workspace's marks for the conversations it lists, and reads them back", () => {
		const storage = memoryStorage();
		const place = { storage, channel: "stable" };
		expect(readAlertMarks("studio", place)).toBeUndefined();
		writeAlertMarks(
			"studio",
			new Map([
				["dm-ray", 4],
				["design", 9],
				["gone", 2],
			]),
			["dm-ray", "design"],
			place,
		);
		expect(readAlertMarks("studio", place)).toEqual(
			new Map([
				["dm-ray", 4],
				["design", 9],
			]),
		);
		// A conversation no longer listed goes; one kept higher stays.
		writeAlertMarks("studio", new Map([["dm-ray", 3]]), ["dm-ray"], place);
		expect(readAlertMarks("studio", place)).toEqual(new Map([["dm-ray", 4]]));
	});

	it("reads nothing, as on a first run, when the marks are cleared or not readable", () => {
		const storage = memoryStorage();
		const place = { storage, channel: "stable" };
		writeAlertMarks("studio", new Map([["dm-ray", 4]]), ["dm-ray"], place);
		storage.items.clear();
		expect(readAlertMarks("studio", place)).toBeUndefined();
		for (const kept of ["{", "[]", "3", '{"dm-ray":-1}', '{"dm-ray":"4"}']) {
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
		writeAlertMarks("studio", new Map([["dm-ray", 4]]), ["dm-ray"], {
			storage,
			channel: "stable",
		});
		writeAlertMarks("studio", new Map([["dm-ray", 9]]), ["dm-ray"], {
			storage,
			channel: "dev",
		});
		expect(readAlertMarks("studio", { storage, channel: "stable" })).toEqual(
			new Map([["dm-ray", 4]]),
		);
		pruneAlertMarks(new Set(), { storage, channel: "dev" });
		expect(
			readAlertMarks("studio", { storage, channel: "dev" }),
		).toBeUndefined();
		expect(readAlertMarks("studio", { storage, channel: "stable" })).toEqual(
			new Map([["dm-ray", 4]]),
		);
	});

	it("lets go the marks of workspaces this computer left", () => {
		const storage = memoryStorage();
		const place = { storage, channel: "stable" };
		storage.items.set("other-key", "kept");
		writeAlertMarks("studio", new Map([["dm-ray", 4]]), ["dm-ray"], place);
		writeAlertMarks("lab", new Map([["general", 2]]), ["general"], place);
		pruneAlertMarks(new Set(["studio"]), place);
		expect(readAlertMarks("studio", place)).toEqual(new Map([["dm-ray", 4]]));
		expect(readAlertMarks("lab", place)).toBeUndefined();
		expect(storage.items.get("other-key")).toBe("kept");
	});
});

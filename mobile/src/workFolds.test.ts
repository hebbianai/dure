import { describe, expect, it } from "vitest";
import { loadWorkFolds, saveWorkFold } from "./workFolds";

/** A storage that keeps what it is given. */
function storage(initial: Record<string, string> = {}) {
	const kept = new Map(Object.entries(initial));
	return {
		getItem: (key: string) => kept.get(key) ?? null,
		setItem: (key: string, value: string) => void kept.set(key, value),
		removeItem: (key: string) => void kept.delete(key),
		kept,
	};
}

describe("the Work list's folded groups", () => {
	it("keeps a folded group folded, and forgets it when it opens again", () => {
		const phone = storage();
		expect([...loadWorkFolds(phone)]).toEqual([]);
		saveWorkFold("project:web-app", true, phone);
		saveWorkFold("pinned", true, phone);
		saveWorkFold("pinned", true, phone);
		expect([...loadWorkFolds(phone)]).toEqual(["project:web-app", "pinned"]);
		saveWorkFold("project:web-app", false, phone);
		expect([...loadWorkFolds(phone)]).toEqual(["pinned"]);
		saveWorkFold("pinned", false, phone);
		// Nothing folded keeps nothing.
		expect(phone.kept.size).toBe(0);
	});

	it("reads what it can't make sense of as nothing folded", () => {
		expect([...loadWorkFolds(storage({ "dure.work.foldedGroups": "{" }))]).toEqual([]);
		expect([...loadWorkFolds(storage({ "dure.work.foldedGroups": '{"pinned":true}' }))]).toEqual([]);
		expect([...loadWorkFolds(storage({ "dure.work.foldedGroups": '["pinned",3,null]' }))]).toEqual(["pinned"]);
	});

	it("goes on when the storage refuses", () => {
		const refusing = {
			getItem: () => null,
			setItem: () => {
				throw new Error("full");
			},
			removeItem: () => {},
		};
		expect(() => saveWorkFold("pinned", true, refusing)).not.toThrow();
	});
});

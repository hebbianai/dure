import { describe, expect, it } from "vitest";
import { APP_STORE_URL } from "./openExternal";
import { phoneStoreUrl, phoneUpdateNotices, savePhoneUpdateDismissal } from "./phoneUpdate";

function memoryStorage(initial: Record<string, string> = {}): Pick<Storage, "getItem" | "setItem"> {
	const values = new Map(Object.entries(initial));
	return {
		getItem: (key) => values.get(key) ?? null,
		setItem: (key, value) => {
			values.set(key, value);
		},
	};
}

const computer = (hubId: string, hubLabel: string, newerPhoneFeature?: number) => ({
	hubId,
	hubLabel,
	newerPhoneFeature,
});

describe("phoneUpdateNotices", () => {
	it("names each computer that serves a newer phone feature, and no other", () => {
		const notices = phoneUpdateNotices(
			[computer("SHA256:a", "Studio", 3), computer("SHA256:b", "Laptop"), computer("SHA256:c", "Build box", 2)],
			memoryStorage(),
		);

		expect(notices).toEqual([
			{ hubId: "SHA256:c", computer: "Build box", feature: 2 },
			{ hubId: "SHA256:a", computer: "Studio", feature: 3 },
		]);
	});

	it("keeps a line put away until that computer serves something newer", () => {
		const storage = memoryStorage();
		const [studio] = phoneUpdateNotices([computer("SHA256:a", "Studio", 2)], storage);
		savePhoneUpdateDismissal(studio, storage);

		expect(phoneUpdateNotices([computer("SHA256:a", "Studio", 2)], storage)).toEqual([]);
		// Another computer at the same feature still says it.
		expect(phoneUpdateNotices([computer("SHA256:b", "Laptop", 2)], storage)).toHaveLength(1);
		expect(phoneUpdateNotices([computer("SHA256:a", "Studio", 3)], storage)).toEqual([
			{ hubId: "SHA256:a", computer: "Studio", feature: 3 },
		]);
	});

	it("keeps every computer's put-away line when another is put away", () => {
		const storage = memoryStorage();
		const both = [computer("SHA256:a", "Studio", 2), computer("SHA256:b", "Laptop", 2)];
		for (const notice of phoneUpdateNotices(both, storage)) savePhoneUpdateDismissal(notice, storage);

		expect(phoneUpdateNotices(both, storage)).toEqual([]);
	});

	it.each(["not json", "[2]", '{"SHA256:a":"2"}', "null"])(
		"reads a stored %s as nothing put away",
		(stored) => {
			const notices = phoneUpdateNotices(
				[computer("SHA256:a", "Studio", 2)],
				memoryStorage({ "dure.phoneUpdate.v1": stored }),
			);
			expect(notices).toHaveLength(1);
		},
	);
});

describe("phoneStoreUrl", () => {
	it("opens the App Store page on an iPhone", () => {
		expect(
			phoneStoreUrl(
				"Mozilla/5.0 (iPhone; CPU iPhone OS 27_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148",
			),
		).toBe(APP_STORE_URL);
	});

	it("offers no store on Android, where Dure has no listing", () => {
		expect(
			phoneStoreUrl("Mozilla/5.0 (Linux; Android 16; SM-S928N Build/BP2A; wv) AppleWebKit/537.36"),
		).toBeUndefined();
	});
});

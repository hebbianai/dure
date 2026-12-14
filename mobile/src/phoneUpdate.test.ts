import { describe, expect, it } from "vitest";
import { APP_STORE_URL } from "./openExternal";
import {
	phoneStoreUrl,
	phoneUpdateMessage,
	phoneUpdateNotice,
	savePhoneUpdateDismissal,
} from "./phoneUpdate";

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

describe("phoneUpdateNotice", () => {
	it("names, in one notice, each computer that serves a newer phone feature, and no other", () => {
		const notice = phoneUpdateNotice(
			[computer("SHA256:a", "Studio", 3), computer("SHA256:b", "Laptop"), computer("SHA256:c", "Build box", 2)],
			memoryStorage(),
		);

		expect(notice).toEqual({
			computers: [
				{ hubId: "SHA256:c", computer: "Build box", feature: 2 },
				{ hubId: "SHA256:a", computer: "Studio", feature: 3 },
			],
		});
	});

	it("says nothing while every computer serves what this phone shows", () => {
		expect(phoneUpdateNotice([computer("SHA256:a", "Studio")], memoryStorage())).toBeUndefined();
		expect(phoneUpdateNotice([], memoryStorage())).toBeUndefined();
	});

	it("puts the line away for every computer it names, until one serves something newer", () => {
		const storage = memoryStorage();
		const both = [computer("SHA256:a", "Studio", 2), computer("SHA256:b", "Laptop", 2)];
		savePhoneUpdateDismissal(phoneUpdateNotice(both, storage)!, storage);

		expect(phoneUpdateNotice(both, storage)).toBeUndefined();
		// Another computer at the same feature still says it.
		expect(phoneUpdateNotice([...both, computer("SHA256:c", "Mini", 2)], storage)?.computers).toEqual([
			{ hubId: "SHA256:c", computer: "Mini", feature: 2 },
		]);
		// Back for the one that moved on, naming only it.
		expect(
			phoneUpdateNotice([computer("SHA256:a", "Studio", 3), computer("SHA256:b", "Laptop", 2)], storage)
				?.computers,
		).toEqual([{ hubId: "SHA256:a", computer: "Studio", feature: 3 }]);
	});

	it("keeps what was put away before when the line is put away again", () => {
		const storage = memoryStorage();
		savePhoneUpdateDismissal(phoneUpdateNotice([computer("SHA256:a", "Studio", 2)], storage)!, storage);
		savePhoneUpdateDismissal(phoneUpdateNotice([computer("SHA256:b", "Laptop", 2)], storage)!, storage);

		expect(
			phoneUpdateNotice([computer("SHA256:a", "Studio", 2), computer("SHA256:b", "Laptop", 2)], storage),
		).toBeUndefined();
	});

	it.each(["not json", "[2]", '{"SHA256:a":"2"}', "null"])(
		"reads a stored %s as nothing put away",
		(stored) => {
			const notice = phoneUpdateNotice(
				[computer("SHA256:a", "Studio", 2)],
				memoryStorage({ "dure.phoneUpdate.v1": stored }),
			);
			expect(notice?.computers).toHaveLength(1);
		},
	);
});

describe("phoneUpdateMessage", () => {
	const named = (...names: string[]) => ({
		computers: names.map((name, index) => ({ hubId: `SHA256:${index}`, computer: name, feature: 2 })),
	});

	it("names one computer", () => {
		expect(phoneUpdateMessage(named("QA Mac"))).toEqual({
			id: "home.phoneUpdate.one",
			values: { computer: "QA Mac" },
		});
	});

	it("names both of two computers", () => {
		expect(phoneUpdateMessage(named("QA Mac", "Studio Mac mini"))).toEqual({
			id: "home.phoneUpdate.two",
			values: { first: "QA Mac", second: "Studio Mac mini" },
		});
	});

	it("names the first of more and counts the others", () => {
		expect(phoneUpdateMessage(named("build-server", "QA Mac", "Studio Mac mini", "Mini"))).toEqual({
			id: "home.phoneUpdate.many",
			values: { computer: "build-server", others: 3 },
		});
	});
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

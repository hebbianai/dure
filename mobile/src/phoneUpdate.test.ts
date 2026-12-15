import { describe, expect, it } from "vitest";
import { APP_STORE_URL, TESTFLIGHT_URL } from "./openExternal";
import type { PhoneUpdateSource } from "./appStore";
import {
	type DismissiblePhoneUpdate,
	type PhoneUpdateNotice,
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

/** A store that lists a newer phone than this one. */
const NEWER: PhoneUpdateSource = { page: APP_STORE_URL, store: { newer: "0.1.13" } };

/** The line about newer features, which the person may put away. */
function dismissible(notice: PhoneUpdateNotice | undefined): DismissiblePhoneUpdate {
	if (notice?.kind !== "features") throw new Error(`no line to put away: ${JSON.stringify(notice)}`);
	return notice;
}

describe("phoneUpdateNotice", () => {
	it("names, in one notice, each computer that serves a newer phone feature, and no other", () => {
		const notice = phoneUpdateNotice(
			[computer("SHA256:a", "Studio", 3), computer("SHA256:b", "Laptop"), computer("SHA256:c", "Build box", 2)],
			[], NEWER,
			memoryStorage(),
		);

		expect(notice).toEqual({
			kind: "features",
			computers: [
				{ hubId: "SHA256:c", computer: "Build box", feature: 2 },
				{ hubId: "SHA256:a", computer: "Studio", feature: 3 },
			],
		});
	});

	it("waits until the store lists a newer phone, and has nothing to wait for without one", () => {
		const ahead = [computer("SHA256:a", "Studio", 2)];
		expect(phoneUpdateNotice(ahead, [], { page: APP_STORE_URL, store: {} }, memoryStorage())).toBeUndefined();
		expect(phoneUpdateNotice(ahead, [], NEWER, memoryStorage())?.computers).toHaveLength(1);
		// No store to wait for: TestFlight is ahead of the store, and Android has none.
		expect(phoneUpdateNotice(ahead, [], { page: TESTFLIGHT_URL }, memoryStorage())?.computers).toHaveLength(1);
		expect(phoneUpdateNotice(ahead, [], {}, memoryStorage())?.computers).toHaveLength(1);
	});

	it("says nothing while every computer serves what this phone shows", () => {
		expect(phoneUpdateNotice([computer("SHA256:a", "Studio")], [], NEWER, memoryStorage())).toBeUndefined();
		expect(phoneUpdateNotice([], [], NEWER, memoryStorage())).toBeUndefined();
	});

	it("puts the line away for every computer it names, until one serves something newer", () => {
		const storage = memoryStorage();
		const both = [computer("SHA256:a", "Studio", 2), computer("SHA256:b", "Laptop", 2)];
		savePhoneUpdateDismissal(dismissible(phoneUpdateNotice(both, [], NEWER, storage)), storage);

		expect(phoneUpdateNotice(both, [], NEWER, storage)).toBeUndefined();
		// Another computer at the same feature still says it.
		expect(phoneUpdateNotice([...both, computer("SHA256:c", "Mini", 2)], [], NEWER, storage)?.computers).toEqual([
			{ hubId: "SHA256:c", computer: "Mini", feature: 2 },
		]);
		// Back for the one that moved on, naming only it.
		expect(
			phoneUpdateNotice([computer("SHA256:a", "Studio", 3), computer("SHA256:b", "Laptop", 2)], [], NEWER, storage)
				?.computers,
		).toEqual([{ hubId: "SHA256:a", computer: "Studio", feature: 3 }]);
	});

	it("keeps what was put away before when the line is put away again", () => {
		const storage = memoryStorage();
		savePhoneUpdateDismissal(dismissible(phoneUpdateNotice([computer("SHA256:a", "Studio", 2)], [], NEWER, storage)), storage);
		savePhoneUpdateDismissal(dismissible(phoneUpdateNotice([computer("SHA256:b", "Laptop", 2)], [], NEWER, storage)), storage);

		expect(
			phoneUpdateNotice([computer("SHA256:a", "Studio", 2), computer("SHA256:b", "Laptop", 2)], [], NEWER, storage),
		).toBeUndefined();
	});

	it.each(["not json", "[2]", '{"SHA256:a":"2"}', "null"])(
		"reads a stored %s as nothing put away",
		(stored) => {
			const notice = phoneUpdateNotice(
				[computer("SHA256:a", "Studio", 2)],
				[], NEWER,
				memoryStorage({ "dure.phoneUpdate.v1": stored }),
			);
			expect(notice?.computers).toHaveLength(1);
		},
	);

	/**
	 * Nothing of theirs shows, so the line says why: without waiting for the
	 * store, and for good, since putting it away would leave them missing
	 * unexplained. It names only them; the same update shows the rest.
	 */
	it("names the computers whose lists this version can't read, at once and for good", () => {
		const storage = memoryStorage();
		const ahead = [computer("SHA256:a", "Studio", 2)];
		savePhoneUpdateDismissal(dismissible(phoneUpdateNotice(ahead, [], NEWER, storage)), storage);
		const unreadable = [
			{ hubId: "SHA256:c", hubLabel: "Build box" },
			{ hubId: "SHA256:b", hubLabel: "Laptop" },
		];

		for (const source of [NEWER, { page: APP_STORE_URL, store: {} }, {}]) {
			expect(phoneUpdateNotice([...ahead, computer("SHA256:d", "Mini", 2)], unreadable, source, storage)).toEqual({
				kind: "unreadable",
				computers: [
					{ hubId: "SHA256:c", computer: "Build box" },
					{ hubId: "SHA256:b", computer: "Laptop" },
				],
			});
		}
	});
});

describe("phoneUpdateMessage", () => {
	const named = (...names: string[]) => ({
		kind: "features" as const,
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

	it("says that a list can't be read, by the same count", () => {
		const unreadable = (...names: string[]) => ({
			kind: "unreadable" as const,
			computers: names.map((name, index) => ({ hubId: `SHA256:${index}`, computer: name })),
		});
		expect(phoneUpdateMessage(unreadable("QA Mac"))).toEqual({
			id: "home.phoneUpdate.unreadable.one",
			values: { computer: "QA Mac" },
		});
		expect(phoneUpdateMessage(unreadable("QA Mac", "Studio"))).toEqual({
			id: "home.phoneUpdate.unreadable.two",
			values: { first: "QA Mac", second: "Studio" },
		});
		expect(phoneUpdateMessage(unreadable("QA Mac", "Studio", "Mini"))).toEqual({
			id: "home.phoneUpdate.unreadable.many",
			values: { computer: "QA Mac", others: 2 },
		});
	});
});

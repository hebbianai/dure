import { describe, expect, it } from "vitest";
import {
	afterWholeList,
	closedPlaces,
	type PlaceConflicts,
	placeNotice,
	withPlaceConflicts,
	writingAnyway,
} from "@/lib/team/client/placeConflicts";

const NONE: PlaceConflicts = new Map();
const PRIVATE = { kind: "channel", visibility: "private" } as const;
const DIRECT = { kind: "dm", visibility: "private" } as const;
const OPEN = { kind: "channel", visibility: "open" } as const;
const told = (as: string) => [{ id: "c", told: as }];
const notice = (held: PlaceConflicts, place: Parameters<typeof placeNotice>[0] = PRIVATE) =>
	placeNotice(place, held.get("c"));

describe("a conversation the host tells of as another place", () => {
	it("closes the composer where writing was for someone, and only says so in an open channel", () => {
		const held = withPlaceConflicts(NONE, told("open"));
		expect(notice(held, PRIVATE)).toBe("closed");
		expect(notice(held, DIRECT)).toBe("closed");
		// Between two people, whatever else it says of itself.
		expect(notice(held, { kind: "dm", visibility: "open" })).toBe("closed");
		expect(notice(held, OPEN)).toBe("told");
		expect(notice(NONE)).toBeUndefined();
	});

	it("stays closed when the host goes back to the truth, until the person writes anyway", () => {
		const back = afterWholeList(withPlaceConflicts(NONE, told("open")), []);
		expect(notice(back, PRIVATE)).toBe("closed");
		expect(notice(writingAnyway(back, "c"), PRIVATE)).toBeUndefined();
		// An open channel never closed: there is nothing left to say.
		expect(notice(back, OPEN)).toBeUndefined();
	});

	it("stays open for the person until the host's answer is something else again", () => {
		const open = writingAnyway(withPlaceConflicts(NONE, told("open")), "c");
		expect(notice(open)).toBe("told");
		expect(notice(withPlaceConflicts(open, told("open")))).toBe("told");
		expect(notice(afterWholeList(open, told("open")))).toBe("told");
		expect(notice(withPlaceConflicts(open, told("dm")))).toBe("closed");
		// Back to the truth it stays open; and then something else again.
		const back = afterWholeList(open, []);
		expect(notice(back)).toBeUndefined();
		expect(notice(withPlaceConflicts(back, told("open")))).toBe("closed");
	});

	it("takes a page that only says there is a conflict for no change of what the host told", () => {
		const open = writingAnyway(withPlaceConflicts(NONE, told("open")), "c");
		expect(notice(withPlaceConflicts(open, [{ id: "c" }]))).toBe("told");
		expect(notice(withPlaceConflicts(NONE, [{ id: "c" }]))).toBe("closed");
	});

	it("changes nothing, not even the map, when there is nothing new", () => {
		const held = withPlaceConflicts(NONE, told("open"));
		expect(withPlaceConflicts(held, told("open"))).toBe(held);
		expect(withPlaceConflicts(held, [])).toBe(held);
		expect(afterWholeList(held, told("open"))).toBe(held);
		expect(writingAnyway(held, "other")).toBe(held);
	});

	it("resends nothing to a closed conversation, nor to one this app can't say what it was", () => {
		const found = [{ id: "private", told: "open" }, { id: "open", told: "dm" }, { id: "gone", told: "open" }];
		const listed = new Map([
			["private", { conversation: PRIVATE }],
			["open", { conversation: OPEN }],
			["other", { conversation: PRIVATE }],
		]);
		const held = withPlaceConflicts(NONE, found);
		expect(closedPlaces(held, listed)).toEqual(["private", "gone"]);
		expect(closedPlaces(writingAnyway(held, "private"), listed)).toEqual(["gone"]);
		// The host goes back to the truth, or stops listing one: what the
		// person did not open stays as it is.
		expect(closedPlaces(afterWholeList(held, []), listed)).toEqual(["private", "gone"]);
		expect(closedPlaces(writingAnyway(afterWholeList(held, []), "gone"), listed)).toEqual(["private"]);
	});
});

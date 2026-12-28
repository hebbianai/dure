import { describe, expect, it } from "vitest";
import type { HubSessions } from "./allSessions";
import { OWN_BOX } from "./hostListing";
import { personalPlaces, placeId, placeOf } from "./personalPlaces";

const account = { user: "dev", host_key_fingerprints: ["SHA256:k"] };

function listing(overrides: Partial<HubSessions> = {}): HubSessions {
	return {
		hubId: "hub-mac",
		hubLabel: "Mac",
		reachable: true,
		sessions: [
			{ box_id: "gate", box_label: " build-01 " },
			{ box_id: OWN_BOX, box_label: "" },
		] as unknown as HubSessions["sessions"],
		personal: true,
		boxes: [
			{ box_id: "gate", ...account },
			{ box_id: "quiet", ...account },
		],
		...overrides,
	};
}

describe("personalPlaces", () => {
	it("names a computer's own place by the computer, as before servers", () => {
		expect(placeId("hub-mac", OWN_BOX)).toBe("hub-mac");
		expect(placeOf("hub-mac")).toEqual({ hubId: "hub-mac", boxId: OWN_BOX });
	});

	it("names a server's place by the computer and the server, and takes it apart again", () => {
		const id = placeId("hub-mac", "gate");
		expect(id).not.toBe("hub-mac");
		expect(placeOf(id)).toEqual({ hubId: "hub-mac", boxId: "gate" });
	});

	it("lists each computer's own place, then each server it lists, by the server's name", () => {
		const places = personalPlaces([{ id: "hub-mac", label: "Mac" }], { "hub-mac": listing() }, new Map());
		expect(places).toEqual([
			{ id: "hub-mac", hubId: "hub-mac", label: "Mac" },
			{ id: placeId("hub-mac", "gate"), hubId: "hub-mac", label: "build-01" },
			{ id: placeId("hub-mac", "quiet"), hubId: "hub-mac", label: "quiet" },
		]);
	});

	it("leaves out a server a paired full Host speaks for, and the servers of a Host's own hub", () => {
		const held = new Map([["hub-mac", new Map([["gate", { hubId: "hub-host", label: "build-01" }]])]]);
		const places = personalPlaces(
			[
				{ id: "hub-mac", label: "Mac" },
				{ id: "hub-host", label: "dev on build-01" },
			],
			{ "hub-mac": listing(), "hub-host": listing({ hubId: "hub-host", account }) },
			held,
		);
		expect(places.map((place) => place.id)).toEqual(["hub-mac", placeId("hub-mac", "quiet"), "hub-host"]);
	});

	it("lists only the computer while it has not listed anything yet", () => {
		const places = personalPlaces([{ id: "hub-mac", label: "Mac" }], {}, new Map());
		expect(places).toEqual([{ id: "hub-mac", hubId: "hub-mac", label: "Mac" }]);
	});

	it("names a server without terminal rows by its HubBox box_label (#2690)", () => {
		const places = personalPlaces(
			[{ id: "hub-mac", label: "Mac" }],
			{
				"hub-mac": listing({
					sessions: [],
					boxes: [{ box_id: "quiet", box_label: "Quiet Build Box", ...account }],
				}),
			},
			new Map(),
		);
		expect(places).toEqual([
			{ id: "hub-mac", hubId: "hub-mac", label: "Mac" },
			{ id: placeId("hub-mac", "quiet"), hubId: "hub-mac", label: "Quiet Build Box" },
		]);
	});
});

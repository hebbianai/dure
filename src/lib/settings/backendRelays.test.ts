import { describe, expect, it } from "vitest";
import type {
	ClientLinkConsentsV1,
	ClientLinkConsentViewV1,
	ClientLinkRelayViewV1,
} from "@/lib/ipc/dureClientLinkConsents";
import {
	messagesOnFor,
	relayLinesOf,
	relayTargetsOf,
} from "@/lib/settings/backendRelays";

const consent = (profileId: string, holds = true): ClientLinkConsentViewV1 => ({
	profileId,
	scope: "any",
	grantedVia: "presence",
	grantedAtMs: 1,
	holds,
});
const relay = (
	from: string,
	to: string,
	holds = true,
): ClientLinkRelayViewV1 => ({
	from,
	to,
	grantedVia: "presence",
	grantedAtMs: 2,
	holds,
});
const consents = (
	extra: Partial<ClientLinkConsentsV1> = {},
): ClientLinkConsentsV1 => ({
	asks: "presence",
	keyUsable: true,
	consents: [consent("build-box"), consent("gpu-box"), consent("ci-box")],
	relays: [],
	...extra,
});
const backend = (profileId: string, host: string | null) => ({
	profileId,
	remote: host ? { host } : null,
});
const backends = [
	backend("local", null),
	backend("build-box", "build.example.test"),
	backend("gpu-box", "gpu.example.test"),
	backend("ci-box", "ci.example.test"),
];

describe("messagesOnFor", () => {
	const on = (profileId: string, held: Partial<ClientLinkConsentsV1>) => {
		const { through, others } = messagesOnFor(profileId, consents(held));
		return [through.map((consent) => consent.profileId), others];
	};
	const build = { ...consent("build-box"), alsoFor: ["build-box-2", "build-box-3"] };

	it("says which consent is for a profile's backend, and every other profile of it", () => {
		const one = { consents: [build, consent("gpu-box")] };
		expect(on("build-box", one)).toEqual([["build-box"], ["build-box-2", "build-box-3"]]);
		expect(on("build-box-2", one)).toEqual([["build-box"], ["build-box", "build-box-3"]]);
		expect(on("gpu-box", one)).toEqual([["gpu-box"], []]);
		expect(on("ci-box", one)).toEqual([[], []]);
		// A backend that doesn't say.
		expect(on("build-box-2", { consents: [consent("build-box")] })).toEqual([[], []]);
	});

	it("says both where two hold, the profile's own first, and none while none can", () => {
		const both = [build, { ...consent("build-box-2"), alsoFor: ["build-box", "build-box-3"] }];
		expect(on("build-box-2", { consents: both })).toEqual([
			["build-box-2", "build-box"],
			["build-box", "build-box-3"],
		]);
		expect(on("build-box-3", { consents: both })[0]).toEqual(["build-box", "build-box-2"]);
		expect(on("build-box-2", { consents: both, keyUsable: false })).toEqual([[], []]);
	});
});

describe("relayLinesOf", () => {
	it("shows each relay on both backends' cards, from each one's side, those from it first", () => {
		const read = consents({
			relays: [
				relay("gpu-box", "build-box"),
				relay("build-box", "gpu-box"),
				relay("build-box", "ci-box"),
			],
		});
		expect(
			relayLinesOf("build-box", read).map(
				({ relay: { from, to }, side }) => `${side} ${from}>${to}`,
			),
		).toEqual([
			"from build-box>ci-box",
			"from build-box>gpu-box",
			"to gpu-box>build-box",
		]);
		expect(relayLinesOf("ci-box", read).map(({ side }) => side)).toEqual([
			"to",
		]);
	});

	it("says a relay passes only while it holds and consents can hold", () => {
		const held = consents({ relays: [relay("build-box", "gpu-box")] });
		expect(relayLinesOf("build-box", held)[0]).toMatchObject({
			passes: true,
			canTurnOnAgain: false,
		});
		expect(
			relayLinesOf("build-box", { ...held, keyUsable: false })[0],
		).toMatchObject({ passes: false, canTurnOnAgain: false });
	});

	it("offers a relay that no longer passes again only while messages from both backends are on", () => {
		const lapsed = [relay("build-box", "gpu-box", false)];
		expect(
			relayLinesOf("gpu-box", consents({ relays: lapsed }))[0],
		).toMatchObject({ passes: false, canTurnOnAgain: true });
		expect(
			relayLinesOf(
				"gpu-box",
				consents({
					relays: lapsed,
					consents: [consent("build-box"), consent("gpu-box", false)],
				}),
			)[0],
		).toMatchObject({ passes: false, canTurnOnAgain: false });
	});

	it("shows a relay on every Host of its two backends", () => {
		const read = consents({
			consents: [
				{ ...consent("build-box"), alsoFor: ["build-box-2"] },
				{ ...consent("gpu-box"), alsoFor: ["gpu-box-2"] },
			],
			relays: [relay("build-box", "gpu-box")],
		});
		const sides = (profileId: string) =>
			relayLinesOf(profileId, read).map(({ side }) => side);
		expect(["build-box", "build-box-2"].map(sides)).toEqual([["from"], ["from"]]);
		expect(["gpu-box", "gpu-box-2"].map(sides)).toEqual([["to"], ["to"]]);
		expect(sides("ci-box")).toEqual([]);
	});

	it("shows none where this computer's backend passes no relays", () => {
		expect(relayLinesOf("build-box", consents({ relays: null }))).toEqual([]);
	});
});

describe("relayTargetsOf", () => {
	it("offers each other remote backend whose messages are on, without a relay from this one yet, by profile", () => {
		const read = consents({ relays: [relay("build-box", "gpu-box", false)] });
		expect(relayTargetsOf("build-box", read, backends)).toEqual([
			{ profileId: "ci-box", host: "ci.example.test" },
		]);
		expect(relayTargetsOf("gpu-box", read, backends)).toEqual([
			{ profileId: "build-box", host: "build.example.test" },
			{ profileId: "ci-box", host: "ci.example.test" },
		]);
	});

	it("offers none to or from a backend whose messages aren't on", () => {
		const read = consents({
			consents: [consent("build-box"), consent("gpu-box", false)],
		});
		expect(relayTargetsOf("build-box", read, backends)).toEqual([]);
		expect(relayTargetsOf("gpu-box", read, backends)).toEqual([]);
		expect(
			relayTargetsOf(
				"build-box",
				{ ...consents(), keyUsable: false },
				backends,
			),
		).toEqual([]);
	});

	it("offers a backend once for all its Hosts, and never one to itself", () => {
		const held = [
			{ ...consent("build-box"), alsoFor: ["ci-box"] },
			{ ...consent("ci-box"), alsoFor: ["build-box"] },
			consent("gpu-box"),
		];
		const to = (profileId: string, relays: ClientLinkRelayViewV1[]) =>
			relayTargetsOf(profileId, consents({ consents: held, relays }), backends).map(
				(target) => target.profileId,
			);
		expect(to("build-box", [])).toEqual(["gpu-box"]);
		expect(to("build-box", [relay("ci-box", "gpu-box")])).toEqual([]);
		expect(to("gpu-box", [relay("gpu-box", "ci-box")])).toEqual([]);
		// From the Host that messages are on through another of.
		const through = [{ ...consent("build-box"), alsoFor: ["ci-box"] }, consent("gpu-box")];
		expect(
			relayTargetsOf("ci-box", consents({ consents: through }), backends),
		).toEqual([{ profileId: "gpu-box", host: "gpu.example.test" }]);
	});

	it("offers none where this computer's backend passes no relays", () => {
		expect(
			relayTargetsOf("build-box", consents({ relays: null }), backends),
		).toEqual([]);
	});
});

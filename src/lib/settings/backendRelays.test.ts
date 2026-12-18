import { describe, expect, it } from "vitest";
import type {
	ClientLinkConsentsV1,
	ClientLinkConsentViewV1,
	ClientLinkRelayViewV1,
} from "@/lib/ipc/dureClientLinkConsents";
import {
	messagesOnThroughOther,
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

describe("messagesOnThroughOther", () => {
	const at = (profileId: string, host: string, port = 22) => ({
		profileId,
		remote: { host, port, user: "dev" },
	});
	const reached = [
		{ profileId: "local", remote: null },
		at("build-box", "build.example.test"),
		at("build-box-2", "build.example.test"),
		at("build-box-vm", "build.example.test", 2222),
	];
	const through = (profileId: string, held: ClientLinkConsentsV1["consents"]) =>
		messagesOnThroughOther(profileId, consents({ consents: held }), reached);

	it("names the profile that has one backend's messages on, for the other that reaches it", () => {
		const on = [consent("build-box")];
		expect(through("build-box-2", on)).toBe("build-box");
		expect(through("build-box", on)).toBeUndefined();
		// Another port is another server.
		expect(through("build-box-vm", on)).toBeUndefined();
		expect(through("local", on)).toBeUndefined();
	});

	it("names none while neither's are on, or both are", () => {
		expect(through("build-box-2", [])).toBeUndefined();
		expect(through("build-box-2", [consent("build-box", false)])).toBeUndefined();
		// Turned on for both at a terminal: each row can still turn its own off.
		const both = [consent("build-box"), consent("build-box-2")];
		expect(through("build-box", both)).toBeUndefined();
		expect(through("build-box-2", both)).toBeUndefined();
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

	it("offers none where this computer's backend passes no relays", () => {
		expect(
			relayTargetsOf("build-box", consents({ relays: null }), backends),
		).toEqual([]);
	});
});

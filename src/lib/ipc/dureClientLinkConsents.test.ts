import { describe, expect, it, vi } from "vitest";
import { selectedDureBackendRoute } from "@/lib/ipc/dureBackendRoute";
import {
	askClientLinkConsent,
	askClientLinkRelay,
	putClientLinkConsent,
	putClientLinkRelay,
	readClientLinkConsents,
	removeClientLinkRelay,
} from "@/lib/ipc/dureClientLinkConsents";
import { agentRuntimeBackendEnvelope } from "@/test/dureAgentRuntimeFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const envelope = {
	...agentRuntimeBackendEnvelope(),
	routeAuthority: testDureBackendRouteAuthority("dure-local", "backend-1"),
};
const answer = (result: unknown) =>
	vi.fn().mockResolvedValue({ ...envelope, result });

const consent = {
	schemaVersion: 1,
	consentId: "c".repeat(32),
	profileId: "build-box",
	destination: { host: "build.example.test", port: 22, user: "dev" },
	hostKeyPin: "d".repeat(64),
	scope: "any",
	grantedVia: "terminal",
	grantedAtMs: 1_700_000_000_000,
	mac: "e".repeat(64),
};
const link = {
	phase: "reading",
	lastReadAtMs: 1_700_000_100_000,
	delivered: 3,
	notDelivered: 0,
	held: 1,
	failuresInARow: 0,
	lastFailure: null,
};

describe("readClientLinkConsents", () => {
	it("reads how the backend asks and each consent, with its link, from this computer's backend", async () => {
		const invoke = answer({
			schemaVersion: 1,
			asks: "terminal",
			keyUsable: true,
			consents: [{ consent, holds: true, alsoFor: ["build-box-2"], link }],
		});
		await expect(readClientLinkConsents(invoke)).resolves.toEqual({
			asks: "terminal",
			keyUsable: true,
			consents: [
				{
					profileId: "build-box",
					scope: "any",
					grantedVia: "terminal",
					grantedAtMs: 1_700_000_000_000,
					holds: true,
					alsoFor: ["build-box-2"],
					link,
				},
			],
			relays: null,
		});
		expect(invoke.mock.calls[0][1]).toMatchObject({
			route: selectedDureBackendRoute("local"),
			operation: "client_link.consents",
		});
	});

	it("reads why a consent no longer holds, and no reason it doesn't know", async () => {
		const read = await readClientLinkConsents(
			answer({
				schemaVersion: 1,
				asks: "presence",
				keyUsable: true,
				consents: [
					{ consent, holds: false, lapsed: "moved" },
					{
						consent: { ...consent, profileId: "gpu-box" },
						holds: false,
						lapsed: "unplugged",
					},
					{
						consent: { ...consent, profileId: "tpu-box" },
						holds: false,
						lapsed: "removals_unreadable",
					},
				],
			}),
		);
		expect(read.consents.map((entry) => entry.lapsed)).toEqual([
			"moved",
			undefined,
			"removals_unreadable",
		]);
	});

	it("reads that a server accepted none of this computer's keys", async () => {
		const denied = { ...link, phase: "parked", lastFailure: "unreachable" };
		const read = async (extra: object) =>
			(
				await readClientLinkConsents(
					answer({
						schemaVersion: 1,
						asks: "presence",
						keyUsable: true,
						consents: [{ consent, holds: true, link: { ...denied, ...extra } }],
					}),
				)
			).consents[0].link;
		await expect(read({ loginDenied: true })).resolves.toEqual({ ...denied, loginDenied: true });
		await expect(read({})).resolves.toEqual(denied);
	});

	it("takes nothing it can't read: another way of asking, a scope or a link it doesn't know", async () => {
		for (const result of [
			{
				schemaVersion: 1,
				asks: "presence",
				keyUsable: true,
				consents: [{ consent, holds: true, alsoFor: [7] }],
			},
			{ schemaVersion: 1, asks: "anyone", keyUsable: true, consents: [] },
			{
				schemaVersion: 1,
				asks: "presence",
				keyUsable: true,
				consents: [{ consent: { ...consent, scope: "everyone" }, holds: true }],
			},
			{
				schemaVersion: 1,
				asks: "presence",
				keyUsable: true,
				consents: [
					{ consent, holds: true, link: { ...link, phase: "racing" } },
				],
			},
		]) {
			await expect(
				readClientLinkConsents(answer(result)),
			).rejects.toMatchObject({
				code: "client_link_response_invalid",
			});
		}
	});
});

describe("relays", () => {
	const end = (profileId: string, host: string) => ({
		profileId,
		destination: {
			host,
			port: 22,
			user: "dev",
			endpoint: "tcp 127.0.0.1:4681",
		},
		hostKeyPin: "d".repeat(64),
	});
	const relay = {
		schemaVersion: 1,
		consentId: "f".repeat(32),
		from: end("build-box", "build.example.test"),
		to: end("gpu-box", "gpu.example.test"),
		grantedVia: "presence",
		grantedAtMs: 1_700_000_200_000,
		mac: "e".repeat(64),
	};
	const listing = (extra: Record<string, unknown>) => ({
		schemaVersion: 1,
		asks: "presence",
		keyUsable: true,
		consents: [],
		...extra,
	});

	it("reads each relay, one way, where this computer's backend says it passes them", async () => {
		const read = await readClientLinkConsents(
			answer(
				listing({
					passesRelays: true,
					relays: [{ relay, holds: false }],
				}),
			),
		);
		expect(read.relays).toEqual([
			{
				from: "build-box",
				to: "gpu-box",
				grantedVia: "presence",
				grantedAtMs: 1_700_000_200_000,
				holds: false,
			},
		]);
	});

	it("reads none from a backend that doesn't say it passes them, whatever it lists", async () => {
		const read = await readClientLinkConsents(
			answer(listing({ relays: [{ relay, holds: true }] })),
		);
		expect(read.relays).toBeNull();
	});

	it("takes no relay it can't read", async () => {
		for (const extra of [
			{ passesRelays: true },
			{
				passesRelays: true,
				relays: [{ relay: { ...relay, grantedVia: "phone" }, holds: true }],
			},
			{ passesRelays: true, relays: [{ relay, holds: "yes" }] },
		]) {
			await expect(
				readClientLinkConsents(answer(listing(extra))),
			).rejects.toMatchObject({ code: "client_link_response_invalid" });
		}
	});

	it("asks, gives and withdraws a relay on this computer's backend, from one profile to another", async () => {
		const ask = answer({
			schemaVersion: 1,
			askId: "a".repeat(32),
			code: "4821",
		});
		await expect(
			askClientLinkRelay("build-box", "gpu-box", ask),
		).resolves.toEqual({
			askId: "a".repeat(32),
			code: "4821",
		});
		const put = answer({ schemaVersion: 1, relay, othersDropped: false });
		await expect(
			putClientLinkRelay("build-box", "gpu-box", "gpu.example.test", put),
		).resolves.toEqual({ othersDropped: false });
		const remove = answer({
			schemaVersion: 1,
			removed: true,
			othersStopped: false,
		});
		await expect(
			removeClientLinkRelay("build-box", "gpu-box", remove),
		).resolves.toEqual({ othersStopped: false });
		const pair = {
			schemaVersion: 1,
			fromProfileId: "build-box",
			toProfileId: "gpu-box",
		};
		expect(ask.mock.calls[0][1]).toMatchObject({
			route: selectedDureBackendRoute("local"),
			operation: "client_link.relay.ask",
			body: pair,
		});
		expect(put.mock.calls[0][1]).toMatchObject({
			route: selectedDureBackendRoute("local"),
			operation: "client_link.relay.put",
			body: { ...pair, typedHost: "gpu.example.test" },
		});
		expect(remove.mock.calls[0][1]).toMatchObject({
			route: selectedDureBackendRoute("local"),
			operation: "client_link.relay.remove",
			body: pair,
		});
	});
});

describe("consent requests", () => {
	it("takes only a four-digit code for the prompt", async () => {
		await expect(
			askClientLinkConsent(
				"build-box",
				"introduced",
				answer({ schemaVersion: 1, askId: "a".repeat(32), code: "48210" }),
			),
		).rejects.toMatchObject({ code: "client_link_response_invalid" });
		await expect(
			askClientLinkConsent(
				"build-box",
				"introduced",
				answer({ schemaVersion: 1, askId: "a".repeat(32), code: "4821" }),
			),
		).resolves.toEqual({ askId: "a".repeat(32), code: "4821" });
	});

	it("sends the host as the person typed it, for the backend to check, and says whether the others were dropped", async () => {
		await expect(
			putClientLinkConsent(
				"build-box",
				"any",
				"build.example.test",
				answer({ schemaVersion: 1, consent }),
			),
		).rejects.toMatchObject({ code: "client_link_response_invalid" });
		const invoke = answer({ schemaVersion: 1, consent, othersDropped: true });
		await expect(
			putClientLinkConsent("build-box", "any", "build.example.test", invoke),
		).resolves.toEqual({ othersDropped: true });
		expect(invoke.mock.calls[0][1]).toMatchObject({
			operation: "client_link.consent.put",
			body: {
				schemaVersion: 1,
				profileId: "build-box",
				scope: "any",
				typedHost: "build.example.test",
			},
		});
	});
});

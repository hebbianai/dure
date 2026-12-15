import { describe, expect, it, vi } from "vitest";
import { selectedDureBackendRoute } from "@/lib/ipc/dureBackendRoute";
import {
	askClientLinkConsent,
	putClientLinkConsent,
	readClientLinkConsents,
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
			consents: [{ consent, holds: true, link }],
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
					link,
				},
			],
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
				],
			}),
		);
		expect(read.consents.map((entry) => entry.lapsed)).toEqual([
			"moved",
			undefined,
		]);
	});

	it("takes nothing it can't read: another way of asking, a scope or a link it doesn't know", async () => {
		for (const result of [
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

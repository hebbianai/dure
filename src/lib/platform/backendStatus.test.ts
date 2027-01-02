import { describe, expect, it } from "vitest";
import type { DureBackendReleaseObservation } from "@/lib/ipc/dureBackendRelease";
import type { ObservedBackend } from "@/lib/platform/backendReleaseWatch";
import {
	type BackendStatus,
	backendStatus,
	backendsByAttention,
	MINIMUM_BACKEND_RELEASE,
	parseBackendStatuses,
} from "@/lib/platform/backendStatus";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";

const APP = "0.2.117";
const REMOTE = { host: "build.example.test", port: 22, user: "dure" };

function observed(
	observation: DureBackendReleaseObservation,
	profile: Partial<ObservedBackend["profile"]> = {},
): ObservedBackend {
	return {
		profile: testDureBackendProfile("vm", "ssh", profile),
		remote: REMOTE,
		observation,
	};
}

const reported = (version: string) => ({ state: "reported", version }) as const;
const LACKS = { missingCapabilities: ["agent_manager.v1"] };

describe("backendStatus", () => {
	it("is current on the app's release or a newer one", () => {
		for (const version of [APP, "0.2.120", "0.10.0"]) {
			expect(backendStatus(observed(reported(version)), APP)).toEqual({
				profileId: "vm",
				remote: REMOTE,
				kind: "current",
				version,
			});
		}
	});

	it("is never outdated on a newer release, whatever it lacks", () => {
		for (const profile of [LACKS, { protocolSupported: false }]) {
			expect(
				backendStatus(observed(reported("0.2.120"), profile), APP),
			).toMatchObject({ kind: "current", version: "0.2.120" });
		}
	});

	it("waits for an older backend once its wait is a long one, whatever its release", () => {
		const since = 1_000_000;
		const waits = (long: boolean, version = "0.2.100") =>
			backendStatus(
				observed(
					{
						state: "reported",
						version,
						waitsForPrevious: { sinceMs: since, long, release: "0.2.99" },
					},
					LACKS,
				),
				APP,
			);

		expect(waits(false).kind).toBe("outdated");
		for (const version of ["0.2.100", APP]) {
			const status = waits(true, version);
			expect(status).toEqual({
				profileId: "vm",
				remote: REMOTE,
				kind: "waiting",
				sinceMs: since,
				previousRelease: "0.2.99",
				version,
			});
			expect(parseBackendStatuses([status])).toEqual([status]);
			expect(
				parseBackendStatuses([{ ...status, previousRelease: "old" }]),
			).toBeUndefined();
		}
	});

	it("only has an update available when it is behind yet lacks nothing", () => {
		for (const version of ["0.2.116", "0.2.100", MINIMUM_BACKEND_RELEASE]) {
			expect(backendStatus(observed(reported(version)), APP)).toMatchObject({
				kind: "behind",
				version,
			});
		}
	});

	it("is outdated when it lacks something the app asks for, at an older or unknown release", () => {
		for (const observation of [
			reported("0.2.116"),
			reported("0.2.63"),
			{ state: "unreported" } as const,
			{ state: "unknown" } as const,
		]) {
			expect(backendStatus(observed(observation, LACKS), APP)).toMatchObject({
				kind: "outdated",
				reason: "features",
				version: observation.state === "reported" ? observation.version : null,
			});
		}
		expect(
			backendStatus(
				observed(reported("0.2.116"), { protocolSupported: false }),
				APP,
			),
		).toMatchObject({ kind: "outdated", reason: "features" });
	});

	it("is outdated below the minimum release even when it lacks nothing", () => {
		expect(backendStatus(observed(reported("0.2.94")), APP)).toEqual({
			profileId: "vm",
			remote: REMOTE,
			kind: "outdated",
			reason: "fix",
			version: "0.2.94",
		});
	});

	it("can't be reached when it gave no answer, whatever its profile lacks", () => {
		for (const profile of [{}, LACKS]) {
			expect(
				backendStatus(observed({ state: "unreachable" }, profile), APP),
			).toEqual({ profileId: "vm", remote: REMOTE, kind: "unreachable" });
		}
	});

	it("names the jump host that stopped the way to it", () => {
		const jumpHost = { name: "bastion-2", failure: "signIn" } as const;
		expect(
			backendStatus(observed({ state: "unreachable", jumpHost }), APP),
		).toEqual({ profileId: "vm", remote: REMOTE, kind: "unreachable", jumpHost });
	});

	it("is gone when Dure isn't installed there any more, whatever its profile lacks or followed", () => {
		for (const profile of [
			{},
			LACKS,
			{
				lastAutomaticRepin: {
					fromRelease: "0.2.110",
					toRelease: "0.2.117",
					atMs: 1,
				},
			},
		]) {
			expect(
				backendStatus(
					{
						...observed(
							{ state: "unreachable", gatewayNotFound: true },
							profile,
						),
						gone: true,
					},
					APP,
				),
			).toEqual({ profileId: "vm", remote: REMOTE, kind: "gone" });
		}
	});

	it("was replaced when another generation runs there, whatever its profile lacks", () => {
		for (const profile of [{}, LACKS]) {
			expect(
				backendStatus(observed({ state: "replaced" }, profile), APP),
			).toEqual({ profileId: "vm", remote: REMOTE, kind: "replaced" });
		}
	});

	it("pins no host key when its profile pins none, naming the Host it is linked to", () => {
		for (const profile of [{}, LACKS]) {
			expect(
				backendStatus(observed({ state: "notPinned" }, profile), APP),
			).toEqual({
				profileId: "vm",
				remote: REMOTE,
				kind: "notPinned",
				hostId: null,
			});
		}
		expect(
			backendStatus(
				observed(
					{ state: "notPinned" },
					{
						target: {
							source: "ssh",
							hostId: "vm",
							appHostId: "ssh-vm",
							remote: { host: "vm.example.test", port: 22, user: "dure" },
						},
					},
				),
				APP,
			),
		).toEqual({
			profileId: "vm",
			remote: REMOTE,
			kind: "notPinned",
			hostId: "ssh-vm",
		});
		// Pinned by itself after an update elsewhere, then left pinning no key:
		// what it was updated to says nothing now.
		expect(
			backendStatus(
				observed(
					{ state: "notPinned" },
					{
						lastAutomaticRepin: {
							toRelease: "0.2.141",
							atMs: 1_765_000_000_000,
						},
					},
				),
				APP,
			),
		).not.toHaveProperty("updatedElsewhere");
	});

	it("names the check that kept a replaced backend from being pinned again by itself", () => {
		const older = {
			check: "olderRelease",
			releases: { running: "0.2.120", pinned: "0.2.131" },
		} as const;
		expect(
			backendStatus(
				{ ...observed({ state: "replaced" }), failedCheck: older },
				APP,
			),
		).toEqual({
			profileId: "vm",
			remote: REMOTE,
			kind: "replaced",
			failedCheck: older,
		});
		expect(backendStatus(observed({ state: "replaced" }), APP)).toEqual({
			profileId: "vm",
			remote: REMOTE,
			kind: "replaced",
		});
	});

	it("says another computer updated it, when this computer followed that by itself", () => {
		const followed = {
			lastAutomaticRepin: { toRelease: "0.2.141", atMs: 1_765_000_000_000 },
		};
		for (const observation of [
			reported("0.2.141"),
			{ state: "unreachable" } as const,
		]) {
			expect(backendStatus(observed(observation, followed), APP)).toMatchObject(
				{
					updatedElsewhere: { release: "0.2.141", atMs: 1_765_000_000_000 },
				},
			);
		}
		// Replaced since: what it was updated to then says nothing now.
		expect(
			backendStatus(observed({ state: "replaced" }, followed), APP),
		).not.toHaveProperty("updatedElsewhere");
		expect(
			backendStatus(observed(reported("0.2.141")), APP),
		).not.toHaveProperty("updatedElsewhere");
	});

	it("is still being checked when an answer without a release leaves nothing to judge", () => {
		expect(backendStatus(observed({ state: "unknown" }), APP)).toMatchObject({
			kind: "checking",
		});
	});

	it("keeps failingLoops on reported backends and drops them on recovery or unreached states", () => {
		const failingLoops = [
			{
				loop: "pull_requests",
				place: "control-plane/src/pull_requests.rs:42",
				sinceMs: 1_700_000_000_000,
			},
		];
		const status = backendStatus(
			observed({ state: "reported", version: APP, failingLoops }),
			APP,
		);
		expect(status).toEqual({
			profileId: "vm",
			remote: REMOTE,
			kind: "current",
			version: APP,
			failingLoops,
		});
		expect(parseBackendStatuses([status])).toEqual([status]);
		expect(
			parseBackendStatuses([
				{
					...status,
					failingLoops: [
						{ loop: "pull_requests", place: "/Users/alice/a.rs:1", sinceMs: 1 },
					],
				},
			]),
		).toBeUndefined();
		expect(
			parseBackendStatuses([
				{
					profileId: "vm",
					remote: REMOTE,
					kind: "unreachable",
					failingLoops,
				},
			]),
		).toBeUndefined();
		expect(
			parseBackendStatuses([
				{
					profileId: "vm",
					remote: REMOTE,
					kind: "outdated",
					reason: "features",
					version: null,
					failingLoops,
				},
			]),
		).toBeUndefined();
		expect(
			parseBackendStatuses([
				{
					...status,
					failingLoops: [
						{
							loop: "pull_requests",
							place: null,
							sinceMs: 9_000_000_000_000_000,
						},
					],
				},
			]),
		).toBeUndefined();
		expect(
			backendStatus(
				observed({ state: "reported", version: APP, failingLoops: [] }),
				APP,
			),
		).not.toHaveProperty("failingLoops");
	});
});

describe("parseBackendStatuses", () => {
	const statuses = [
		{
			profileId: "a",
			remote: REMOTE,
			kind: "outdated",
			reason: "fix",
			version: "0.2.94",
		},
		{ profileId: "b", remote: null, kind: "unreachable" },
		{ profileId: "i", remote: REMOTE, kind: "gone" },
		{ profileId: "e", remote: REMOTE, kind: "replaced" },
		{ profileId: "f", remote: REMOTE, kind: "notPinned", hostId: "ssh-vm" },
		{ profileId: "g", remote: REMOTE, kind: "notPinned", hostId: null },
		{
			profileId: "f",
			remote: REMOTE,
			kind: "replaced",
			failedCheck: {
				check: "olderRelease",
				releases: { running: "0.2.120", pinned: "0.2.131" },
			},
		},
		{
			profileId: "g",
			remote: REMOTE,
			kind: "replaced",
			failedCheck: { check: "otherInstall" },
		},
		{
			profileId: "h",
			remote: REMOTE,
			kind: "current",
			version: "0.2.117",
			updatedElsewhere: { release: "0.2.117", atMs: 1_765_000_000_000 },
		},
		{ profileId: "c", remote: REMOTE, kind: "behind", version: "0.2.110" },
		{
			profileId: "d",
			remote: REMOTE,
			kind: "outdated",
			reason: "features",
			version: null,
		},
	];

	it("reads statuses another window published", () => {
		expect(parseBackendStatuses(structuredClone(statuses))).toEqual(statuses);
	});

	it("refuses a list with one status it can't read whole", () => {
		for (const broken of [
			{ profileId: "a", remote: REMOTE, kind: "outdated", version: "0.2.94" },
			{ profileId: "a", remote: REMOTE, kind: "behind", version: null },
			{ profileId: "a", remote: { ...REMOTE, port: 0 }, kind: "checking" },
			{ profileId: "", remote: REMOTE, kind: "checking" },
			{ profileId: "a", remote: REMOTE, kind: "lost" },
			{
				profileId: "a",
				remote: REMOTE,
				kind: "gone",
				updatedElsewhere: { release: "0.2.141", atMs: 1 },
			},
			{ profileId: "a", remote: REMOTE, kind: "notPinned" },
			{ profileId: "a", remote: REMOTE, kind: "notPinned", hostId: "-x" },
			{ profileId: "a", remote: REMOTE, kind: "notPinned", hostId: "ssh vm" },
			{
				profileId: "a",
				remote: REMOTE,
				kind: "notPinned",
				hostId: null,
				updatedElsewhere: { release: "0.2.141", atMs: 1 },
			},
			{
				profileId: "a",
				remote: REMOTE,
				kind: "replaced",
				failedCheck: "otherInstall",
			},
			{
				profileId: "a",
				remote: REMOTE,
				kind: "replaced",
				failedCheck: {
					check: "otherInstall",
					releases: { running: "0.2.1", pinned: "0.2.2" },
				},
			},
			{
				profileId: "a",
				remote: REMOTE,
				kind: "replaced",
				failedCheck: {
					check: "olderRelease",
					releases: { running: "0.2", pinned: "0.2.2" },
				},
			},
			{
				profileId: "a",
				remote: REMOTE,
				kind: "replaced",
				updatedElsewhere: { release: "0.2.141", atMs: 1 },
			},
			{
				profileId: "a",
				remote: REMOTE,
				kind: "current",
				version: "0.2.141",
				updatedElsewhere: { release: "0.2", atMs: 1 },
			},
			{
				profileId: "a",
				remote: REMOTE,
				kind: "current",
				version: "0.2.141",
				updatedElsewhere: { release: "0.2.141", atMs: 0 },
			},
		]) {
			expect(parseBackendStatuses([...statuses, broken])).toBeUndefined();
		}
		expect(parseBackendStatuses({})).toBeUndefined();
	});
});

describe("backendsByAttention", () => {
	it("puts what needs the person first, by name within each status", () => {
		const status = (profileId: string, kind: BackendStatus["kind"]) =>
			({
				profileId,
				remote: null,
				...(kind === "outdated"
					? { kind, reason: "features", version: null }
					: kind === "behind" || kind === "current"
						? { kind, version: "0.2.110" }
						: kind === "notPinned"
							? { kind, hostId: null }
							: { kind }),
			}) as BackendStatus;
		const backends = [
			status("zeta", "current"),
			status("new", "checking"),
			status("gpu", "behind"),
			status("beta", "outdated"),
			status("away", "unreachable"),
			status("wiped", "gone"),
			status("stuck", "waiting"),
			status("lab", "replaced"),
			status("keys", "notPinned"),
			status("alpha", "outdated"),
			status("ci", "current"),
		];

		expect(
			backendsByAttention(backends).map(({ profileId }) => profileId),
		).toEqual([
			"alpha",
			"beta",
			"lab",
			"keys",
			"wiped",
			"away",
			"stuck",
			"gpu",
			"ci",
			"zeta",
			"new",
		]);
		// The store's own order stays the catalog's.
		expect(backends[0]?.profileId).toBe("zeta");
	});
});

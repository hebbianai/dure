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
import {
	testDureBackendProfile,
	testProfileEvidence,
} from "@/test/dureBackendRouteFixtures";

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
const PROFILE = testProfileEvidence("vm");
const LACKS = { missingCapabilities: ["agent_manager.v1"] };

describe("backendStatus", () => {
	it("is current on the app's release or a newer one", () => {
		for (const version of [APP, "0.2.120", "0.10.0"]) {
			expect(backendStatus(observed(reported(version)), APP)).toEqual({
				profileId: "vm",
				remote: REMOTE,
				profile: PROFILE,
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
			profile: PROFILE,
			kind: "outdated",
			reason: "fix",
			version: "0.2.94",
		});
	});

	it("can't be reached when it gave no answer, whatever its profile lacks", () => {
		for (const profile of [{}, LACKS]) {
			expect(
				backendStatus(observed({ state: "unreachable" }, profile), APP),
			).toEqual({
				profileId: "vm",
				remote: REMOTE,
				profile: PROFILE,
				kind: "unreachable",
			});
		}
	});

	it("was replaced when another generation runs there, whatever its profile lacks", () => {
		for (const profile of [{}, LACKS]) {
			expect(
				backendStatus(observed({ state: "replaced" }, profile), APP),
			).toEqual({
				profileId: "vm",
				remote: REMOTE,
				profile: PROFILE,
				kind: "replaced",
			});
		}
	});

	it("says which Host the profile was pinned for, even when it can't be reached", () => {
		expect(
			backendStatus(
				observed({ state: "unreachable" }, { hostId: "ssh-build" }),
				APP,
			).profile,
		).toEqual({ ...PROFILE, hostId: "ssh-build" });
	});

	it("is still being checked when an answer without a release leaves nothing to judge", () => {
		expect(backendStatus(observed({ state: "unknown" }), APP)).toMatchObject({
			kind: "checking",
		});
	});
});

describe("parseBackendStatuses", () => {
	const profile = (profileId: string) => testProfileEvidence(profileId);
	const statuses = [
		{
			profileId: "a",
			remote: REMOTE,
			profile: profile("a"),
			kind: "outdated",
			reason: "fix",
			version: "0.2.94",
		},
		{ profileId: "b", remote: null, profile: profile("b"), kind: "unreachable" },
		{
			profileId: "e",
			remote: REMOTE,
			profile: { ...profile("e"), hostId: "ssh-V1StGXR8_Z5jdHi6B-myT" },
			kind: "replaced",
		},
		{
			profileId: "c",
			remote: REMOTE,
			profile: profile("c"),
			kind: "behind",
			version: "0.2.110",
		},
		{
			profileId: "d",
			remote: REMOTE,
			profile: profile("d"),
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
			{ profileId: "a", remote: REMOTE, kind: "gone" },
			{ profileId: "a", remote: REMOTE, kind: "checking", profile: undefined },
			{
				profileId: "a",
				remote: REMOTE,
				kind: "checking",
				profile: { ...profile("a"), hostId: "ssh.a" },
			},
			{
				profileId: "a",
				remote: REMOTE,
				kind: "checking",
				profile: { target: { source: "ssh", hostId: "a" } },
			},
		].map((status) => ({ profile: profile("a"), ...status }))) {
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
						: { kind }),
			}) as BackendStatus;
		const backends = [
			status("zeta", "current"),
			status("new", "checking"),
			status("gpu", "behind"),
			status("beta", "outdated"),
			status("away", "unreachable"),
			status("lab", "replaced"),
			status("alpha", "outdated"),
			status("ci", "current"),
		];

		expect(
			backendsByAttention(backends).map(({ profileId }) => profileId),
		).toEqual(["alpha", "beta", "lab", "away", "gpu", "ci", "zeta", "new"]);
		// The store's own order stays the catalog's.
		expect(backends[0]?.profileId).toBe("zeta");
	});
});

import { describe, expect, it } from "vitest";
import type { DureBackendReleaseObservation } from "@/lib/ipc/dureBackendRelease";
import type { ObservedBackend } from "@/lib/platform/backendReleaseWatch";
import {
	backendStatus,
	MINIMUM_BACKEND_RELEASE,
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

	it("only has an update available when it is behind yet lacks nothing", () => {
		for (const version of ["0.2.116", "0.2.100", MINIMUM_BACKEND_RELEASE]) {
			expect(backendStatus(observed(reported(version)), APP)).toMatchObject({
				kind: "behind",
				version,
			});
		}
	});

	it("is outdated when it lacks something the app asks for, at any release", () => {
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
			backendStatus(observed(reported(APP), { protocolSupported: false }), APP),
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

	it("is still being checked when an answer without a release leaves nothing to judge", () => {
		expect(backendStatus(observed({ state: "unknown" }), APP)).toMatchObject({
			kind: "checking",
		});
	});
});

import { describe, expect, it, vi } from "vitest";
import type { DureBackendReleaseObservation } from "@/lib/ipc/dureBackendRelease";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import {
	type BackendReleaseRuntime,
	createBackendReleaseTracker,
	olderBackendRelease,
} from "@/lib/platform/backendReleaseWatch";

function authority(
	profileId: string,
	generation = "generation-1",
): DureBackendRouteAuthorityV1 {
	return {
		schemaVersion: 1,
		profileId,
		revision: `sha256:${generation.padEnd(64, "0").slice(0, 64)}`,
		backend: { id: `backend-${profileId}`, generation },
		target: { source: "local", hostId: "local" },
	};
}

function runtime(
	answers: Record<string, DureBackendReleaseObservation>,
	authorityOf: BackendReleaseRuntime["authority"] = async (profileId) =>
		authority(profileId),
) {
	let now = 0;
	const fake = {
		profileIds: vi.fn(
			async (): Promise<readonly string[]> => Object.keys(answers),
		),
		authority: vi.fn(authorityOf),
		observe: vi.fn(
			async (
				route: DureBackendRouteAuthorityV1,
			): Promise<DureBackendReleaseObservation> => answers[route.profileId],
		),
		now: () => now,
	};
	return {
		fake,
		advance: (ms: number) => {
			now += ms;
		},
	};
}

describe("olderBackendRelease", () => {
	it("names a backend only when it runs an older release than the app", () => {
		const reported = (version: string) =>
			({ state: "reported", version }) as const;
		expect(olderBackendRelease("vm", reported("0.2.63"), "0.2.86")).toEqual({
			profileId: "vm",
			version: "0.2.63",
			appVersion: "0.2.86",
		});
		expect(olderBackendRelease("vm", reported("0.2.86"), "0.2.86")).toBeNull();
		expect(olderBackendRelease("vm", reported("0.2.90"), "0.2.86")).toBeNull();
		expect(olderBackendRelease("vm", reported("0.10.0"), "0.9.9")).toBeNull();
		expect(
			olderBackendRelease("vm", { state: "unknown" }, "0.2.86"),
		).toBeNull();
	});

	it("counts a backend from before the release report as older", () => {
		expect(
			olderBackendRelease("vm", { state: "unreported" }, "0.2.86"),
		).toEqual({ profileId: "vm", version: null, appVersion: "0.2.86" });
	});
});

describe("createBackendReleaseTracker", () => {
	it("lists every older backend in catalog order and nothing once they match", async () => {
		const { fake } = runtime({
			local: { state: "reported", version: "0.2.86" },
			vm: { state: "reported", version: "0.2.63" },
			old: { state: "unreported" },
		});
		const check = createBackendReleaseTracker(fake);

		await expect(check("0.2.86")).resolves.toEqual([
			{ profileId: "vm", version: "0.2.63", appVersion: "0.2.86" },
			{ profileId: "old", version: null, appVersion: "0.2.86" },
		]);
	});

	it("asks each backend once per route revision", async () => {
		let generation = "generation-1";
		const { fake } = runtime(
			{ vm: { state: "reported", version: "0.2.63" } },
			async (profileId) => authority(profileId, generation),
		);
		const check = createBackendReleaseTracker(fake);

		await check("0.2.86");
		await check("0.2.86");
		expect(fake.observe).toHaveBeenCalledTimes(1);

		// The backend was replaced and the profile added again.
		generation = "generation-2";
		fake.observe.mockResolvedValueOnce({
			state: "reported",
			version: "0.2.86",
		});
		await expect(check("0.2.86")).resolves.toEqual([]);
		expect(fake.observe).toHaveBeenCalledTimes(2);
	});

	it("asks an unreachable backend again only after the backoff", async () => {
		const { fake, advance } = runtime({ vm: { state: "unknown" } });
		const check = createBackendReleaseTracker(fake);

		await expect(check("0.2.86")).resolves.toEqual([]);
		await check("0.2.86");
		expect(fake.observe).toHaveBeenCalledTimes(1);

		advance(2_000);
		fake.observe.mockResolvedValueOnce({
			state: "reported",
			version: "0.2.63",
		});
		await expect(check("0.2.86")).resolves.toHaveLength(1);
		expect(fake.observe).toHaveBeenCalledTimes(2);
	});

	it("forgets a removed profile and shows nothing without a catalog", async () => {
		const { fake } = runtime({ vm: { state: "unreported" } });
		const check = createBackendReleaseTracker(fake);
		await expect(check("0.2.86")).resolves.toHaveLength(1);

		fake.profileIds.mockRejectedValueOnce(new Error("catalog missing"));
		await expect(check("0.2.86")).resolves.toEqual([]);

		await check("0.2.86");
		expect(fake.observe).toHaveBeenCalledTimes(2);
	});

	it("skips a profile whose route cannot be resolved", async () => {
		const { fake } = runtime({ vm: { state: "unreported" } }, async () => {
			throw new Error("invalid");
		});
		await expect(createBackendReleaseTracker(fake)("0.2.86")).resolves.toEqual(
			[],
		);
		expect(fake.observe).not.toHaveBeenCalled();
	});

	it("shares one pass between overlapping checks", async () => {
		const { fake } = runtime({ vm: { state: "unreported" } });
		const check = createBackendReleaseTracker(fake);

		const [first, second] = await Promise.all([
			check("0.2.86"),
			check("0.2.86"),
		]);
		expect(first).toBe(second);
		expect(fake.profileIds).toHaveBeenCalledTimes(1);
	});
});

import { describe, expect, it, vi } from "vitest";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { BackendActionOutcome } from "@/lib/ipc/dureBackendActions";
import type { DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";
import type { DureBackendReleaseObservation } from "@/lib/ipc/dureBackendRelease";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import {
	type BackendReleaseRuntime,
	createBackendReleaseTracker,
} from "@/lib/platform/backendReleaseWatch";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";

const REMOTE = { host: "build.example.test", port: 22, user: "dure" };

function authority(
	profileId: string,
	generation = "generation-1",
): DureBackendRouteAuthorityV1 {
	return {
		schemaVersion: 1,
		profileId,
		revision: `sha256:${generation.padEnd(64, "0").slice(0, 64)}`,
		backend: { id: `backend-${profileId}`, generation },
		target: { source: "ssh", hostId: profileId, remote: REMOTE },
	};
}

function runtime(
	answers: Record<string, DureBackendReleaseObservation>,
	authorityOf: BackendReleaseRuntime["authority"] = async (profileId) =>
		authority(profileId),
	profiles: DureBackendProfileSummary[] = Object.keys(answers).map((id) =>
		testDureBackendProfile(id, "ssh"),
	),
) {
	let now = 0;
	const fake = {
		profiles: vi.fn(
			async (): Promise<readonly DureBackendProfileSummary[]> => profiles,
		),
		authority: vi.fn(authorityOf),
		observe: vi.fn(
			async (
				route: DureBackendRouteAuthorityV1,
			): Promise<DureBackendReleaseObservation> => answers[route.profileId],
		),
		// A profile pinned before pins recorded what they reached.
		follow: vi.fn(
			async (_profileId: string): Promise<BackendActionOutcome> => ({
				kind: "refused",
				code: "backend_profiles_repin_unrecorded",
				message: "",
			}),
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

const states = (observed: readonly { observation: { state: string } }[]) =>
	observed.map(({ observation }) => observation.state);

describe("createBackendReleaseTracker", () => {
	it("lists every backend in catalog order with where it runs and what it answered", async () => {
		const local = testDureBackendProfile("local", "local");
		const vm = testDureBackendProfile("vm", "ssh");
		const old = testDureBackendProfile("old", "ssh", {
			missingCapabilities: ["backend.release.v1"],
		});
		const { fake } = runtime(
			{
				local: { state: "reported", version: "0.2.64" },
				vm: { state: "reported", version: "0.2.63" },
				old: { state: "unreported" },
			},
			async (profileId) =>
				profileId === "local"
					? {
							...authority(profileId),
							target: { source: "local", hostId: "local" },
						}
					: authority(profileId),
			[local, vm, old],
		);

		await expect(createBackendReleaseTracker(fake)()).resolves.toEqual([
			{
				profile: local,
				remote: null,
				observation: { state: "reported", version: "0.2.64" },
			},
			{
				profile: vm,
				remote: REMOTE,
				observation: { state: "reported", version: "0.2.63" },
			},
			{ profile: old, remote: REMOTE, observation: { state: "unreported" } },
		]);
	});

	it("asks a backend that answered again only after a few minutes, or when its route changes", async () => {
		let generation = "generation-1";
		const { fake, advance } = runtime(
			{ vm: { state: "reported", version: "0.2.63" } },
			async (profileId) => authority(profileId, generation),
		);
		const check = createBackendReleaseTracker(fake);

		await check();
		advance(60_000);
		await check();
		expect(fake.observe).toHaveBeenCalledTimes(1);

		// The backend was replaced and the profile added again.
		generation = "generation-2";
		await check();
		expect(fake.observe).toHaveBeenCalledTimes(2);

		// Whether it still answers.
		advance(5 * 60_000);
		fake.observe.mockResolvedValueOnce({ state: "unreachable" });
		await expect(check().then(states)).resolves.toEqual(["unreachable"]);
		expect(fake.observe).toHaveBeenCalledTimes(3);
	});

	it("asks a backend that did not answer again only after the backoff", async () => {
		const { fake, advance } = runtime({ vm: { state: "unreachable" } });
		const check = createBackendReleaseTracker(fake);

		await expect(check().then(states)).resolves.toEqual(["unreachable"]);
		await check();
		expect(fake.observe).toHaveBeenCalledTimes(1);

		advance(2_000);
		fake.observe.mockResolvedValueOnce({
			state: "reported",
			version: "0.2.63",
		});
		await expect(check().then(states)).resolves.toEqual(["reported"]);
		expect(fake.observe).toHaveBeenCalledTimes(2);
	});

	it("forgets a removed profile and lists nothing without a catalog", async () => {
		const { fake } = runtime({ vm: { state: "unreported" } });
		const check = createBackendReleaseTracker(fake);
		await expect(check()).resolves.toHaveLength(1);

		fake.profiles.mockRejectedValueOnce(new Error("catalog missing"));
		await expect(check()).resolves.toEqual([]);

		await check();
		expect(fake.observe).toHaveBeenCalledTimes(2);
	});

	it("reads a profile whose route cannot be resolved as unreachable without asking", async () => {
		const { fake } = runtime({ vm: { state: "unreported" } }, async () => {
			throw new DureBackendRequestError(
				"backend_transport_reference_unavailable",
				"the known_hosts file is missing",
				{ kind: "transport" },
			);
		});
		await expect(createBackendReleaseTracker(fake)()).resolves.toEqual([
			{
				profile: testDureBackendProfile("vm", "ssh"),
				remote: null,
				observation: { state: "unreachable" },
			},
		]);
		expect(fake.observe).not.toHaveBeenCalled();
	});

	it("asks anew, after the pass under way, when something made its answer doubtful", async () => {
		const { fake } = runtime({ vm: { state: "reported", version: "0.2.63" } });
		const check = createBackendReleaseTracker(fake);

		const regular = check();
		fake.observe.mockResolvedValueOnce({ state: "reported", version: "0.2.63" });
		fake.observe.mockResolvedValueOnce({ state: "replaced" });
		const anew = check(true);
		await expect(regular.then(states)).resolves.toEqual(["reported"]);
		await expect(anew.then(states)).resolves.toEqual(["replaced"]);
		expect(fake.observe).toHaveBeenCalledTimes(2);
	});

	it("pins a replaced backend again by itself when the CLI vouches for it, and reads it as it stands then", async () => {
		const vm = testDureBackendProfile("vm", "ssh");
		const followed = {
			...vm,
			lastAutomaticRepin: { toRelease: "0.2.141", atMs: 1_765_000_000_000 },
		};
		const { fake } = runtime({ vm: { state: "replaced" } });
		fake.follow.mockImplementationOnce(async () => {
			fake.profiles.mockResolvedValue([followed]);
			fake.authority.mockImplementation(async (profileId) =>
				authority(profileId, "generation-2"),
			);
			fake.observe.mockResolvedValue({ state: "reported", version: "0.2.141" });
			return { kind: "done", version: null };
		});

		await expect(createBackendReleaseTracker(fake)()).resolves.toEqual([
			{
				profile: followed,
				remote: REMOTE,
				observation: { state: "reported", version: "0.2.141" },
			},
		]);
		expect(fake.follow).toHaveBeenCalledExactlyOnceWith("vm");
		expect(fake.observe).toHaveBeenCalledTimes(2);
	});

	it("follows once in a read: a backend still replaced after it was pinned is left to the next", async () => {
		const { fake } = runtime({ vm: { state: "replaced" } });
		fake.follow.mockResolvedValueOnce({ kind: "done", version: null });

		await expect(createBackendReleaseTracker(fake)().then(states)).resolves.toEqual([
			"replaced",
		]);
		expect(fake.follow).toHaveBeenCalledTimes(1);
		expect(fake.observe).toHaveBeenCalledTimes(2);
	});

	it("keeps a check that failed while the profile pins that generation, and asks it once", async () => {
		const { fake, advance } = runtime({ vm: { state: "replaced" } });
		fake.follow.mockResolvedValue({
			kind: "refused",
			code: "backend_profiles_repin_other_install",
			message: "another install of Dure runs there",
		});
		const check = createBackendReleaseTracker(fake);

		const first = await check();
		expect(first[0]).toMatchObject({
			observation: { state: "replaced" },
			followRefusal: "backend_profiles_repin_other_install",
		});
		// Read again once its backoff is over, and while it is not.
		advance(60 * 60_000);
		expect((await check())[0]?.followRefusal).toBe(
			"backend_profiles_repin_other_install",
		);
		expect((await check())[0]?.followRefusal).toBe(
			"backend_profiles_repin_other_install",
		);
		expect(fake.observe).toHaveBeenCalledTimes(2);
		expect(fake.follow).toHaveBeenCalledTimes(1);

		// Pinned again by a person: another generation, nothing to refuse.
		fake.authority.mockImplementation(async (profileId) =>
			authority(profileId, "generation-2"),
		);
		fake.observe.mockResolvedValue({ state: "reported", version: "0.2.141" });
		const pinned = await check(true);
		expect(pinned[0]?.followRefusal).toBeUndefined();
		expect(fake.follow).toHaveBeenCalledTimes(1);
	});

	it("asks again, with the backoff, when the CLI could not make its checks", async () => {
		const { fake, advance } = runtime({ vm: { state: "replaced" } });
		fake.follow.mockResolvedValue({
			kind: "refused",
			code: "backend_profiles_repin_unchecked",
			message: "its install could not be read",
		});
		const check = createBackendReleaseTracker(fake);

		expect((await check())[0]?.followRefusal).toBeUndefined();
		await check();
		expect(fake.follow).toHaveBeenCalledTimes(1);
		advance(60 * 60_000);
		await check();
		expect(fake.follow).toHaveBeenCalledTimes(2);
	});

	it("never pins this computer's own backend again by itself", async () => {
		const { fake } = runtime(
			{ local: { state: "replaced" } },
			async (profileId) => ({
				...authority(profileId),
				target: { source: "local", hostId: "local" },
			}),
			[testDureBackendProfile("local", "local")],
		);

		await expect(createBackendReleaseTracker(fake)().then(states)).resolves.toEqual([
			"replaced",
		]);
		expect(fake.follow).not.toHaveBeenCalled();
	});

	it("shares one pass between overlapping checks", async () => {
		const { fake } = runtime({ vm: { state: "unreported" } });
		const check = createBackendReleaseTracker(fake);

		const [first, second] = await Promise.all([check(), check()]);
		expect(first).toBe(second);
		expect(fake.profiles).toHaveBeenCalledTimes(1);
	});
});

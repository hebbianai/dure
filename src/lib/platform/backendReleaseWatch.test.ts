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

	it("rechecks local backends every minute and any backend with failing loops every 30 seconds", async () => {
		const local = testDureBackendProfile("local", "local");
		const vm = testDureBackendProfile("vm", "ssh");
		const failingLoop = {
			loop: "pull_requests",
			place: "control-plane/src/pull_requests.rs:42",
			sinceMs: 1_700_000_000_000,
		};
		const { fake, advance } = runtime(
			{
				local: { state: "reported", version: "0.3.171" },
				vm: {
					state: "reported",
					version: "0.3.171",
					failingLoops: [failingLoop],
				},
			},
			async (profileId) =>
				profileId === "local"
					? {
							...authority(profileId),
							target: { source: "local", hostId: "local" },
						}
					: authority(profileId),
			[local, vm],
		);
		const check = createBackendReleaseTracker(fake);

		await check();
		expect(fake.observe).toHaveBeenCalledTimes(2);

		// At 30s, the SSH backend with a failing loop is rechecked so recovery clears promptly.
		advance(30_000);
		await check();
		expect(fake.observe).toHaveBeenCalledTimes(3);

		// At 45s (strictly below the 60s watch tick), the local backend is rechecked too.
		advance(15_000);
		await check();
		expect(fake.observe).toHaveBeenCalledTimes(4);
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

	it("pins a replaced backend again by itself beside the pass, then reads it as it stands", async () => {
		const vm = testDureBackendProfile("vm", "ssh");
		const followed = {
			...vm,
			lastAutomaticRepin: { toRelease: "0.2.141", atMs: 1_765_000_000_000 },
		};
		const { fake } = runtime({ vm: { state: "replaced" } });
		let pin: (outcome: BackendActionOutcome) => void = () => {};
		fake.follow.mockImplementationOnce(
			() => new Promise((resolve) => (pin = resolve)),
		);
		const read = vi.fn();
		const check = createBackendReleaseTracker(fake, read);

		// The pass doesn't wait for the pin.
		await expect(check().then(states)).resolves.toEqual(["replaced"]);
		expect(fake.follow).toHaveBeenCalledExactlyOnceWith("vm");

		fake.profiles.mockResolvedValue([followed]);
		fake.authority.mockImplementation(async (profileId) =>
			authority(profileId, "generation-2"),
		);
		fake.observe.mockResolvedValue({ state: "reported", version: "0.2.141" });
		pin({ kind: "done", version: null });
		await vi.waitFor(() => expect(read).toHaveBeenCalledTimes(1));

		await expect(check()).resolves.toEqual([
			{
				profile: followed,
				remote: REMOTE,
				observation: { state: "reported", version: "0.2.141" },
			},
		]);
		expect(fake.follow).toHaveBeenCalledTimes(1);
	});

	it("starts no second pin of a backend while one is under way", async () => {
		const { fake, advance } = runtime({ vm: { state: "replaced" } });
		fake.follow.mockImplementation(() => new Promise(() => {}));
		const check = createBackendReleaseTracker(fake);

		await check();
		advance(60 * 60_000);
		await check();
		expect(fake.observe).toHaveBeenCalledTimes(2);
		expect(fake.follow).toHaveBeenCalledTimes(1);
	});

	it("keeps the backoff when a pin changed nothing there", async () => {
		const { fake, advance } = runtime({ vm: { state: "replaced" } });
		fake.follow.mockResolvedValue({ kind: "done", version: null });
		const read = vi.fn();
		const check = createBackendReleaseTracker(fake, read);

		await check();
		await vi.waitFor(() => expect(read).toHaveBeenCalledTimes(1));
		// The passes that follow come before its backoff, 2 s after one
		// failure and doubling to 5 min, is over.
		for (let pass = 0; pass < 3; pass += 1) {
			advance(500);
			await check();
		}
		expect(fake.follow).toHaveBeenCalledTimes(1);
		advance(60 * 60_000);
		await check();
		expect(fake.follow).toHaveBeenCalledTimes(2);
	});

	it("names a check that failed, with the releases an older one came with, for an hour", async () => {
		const { fake, advance } = runtime({ vm: { state: "replaced" } });
		fake.follow.mockResolvedValue({
			kind: "refused",
			code: "backend_profiles_repin_older_release",
			message: "it runs Dure 0.2.120, and this profile pinned 0.2.131",
			releases: { running: "0.2.120", pinned: "0.2.131" },
		});
		const read = vi.fn();
		const check = createBackendReleaseTracker(fake, read);

		expect((await check())[0]?.failedCheck).toBeUndefined();
		await vi.waitFor(() => expect(read).toHaveBeenCalled());
		const named = {
			check: "olderRelease",
			releases: { running: "0.2.120", pinned: "0.2.131" },
		};
		expect((await check())[0]?.failedCheck).toEqual(named);

		// Read again after its backoff: still refused, not asked again.
		advance(20 * 60_000);
		expect((await check())[0]?.failedCheck).toEqual(named);
		expect(fake.observe).toHaveBeenCalledTimes(2);
		expect(fake.follow).toHaveBeenCalledTimes(1);

		// The host may have changed again since: asked anew after an hour.
		advance(60 * 60_000);
		await check();
		expect(fake.follow).toHaveBeenCalledTimes(2);
	});

	it("names no check for a profile with no record, and asks it once", async () => {
		const { fake, advance } = runtime({ vm: { state: "replaced" } });
		const read = vi.fn();
		const check = createBackendReleaseTracker(fake, read);

		await check();
		await vi.waitFor(() => expect(read).toHaveBeenCalled());
		advance(20 * 60_000);
		expect((await check())[0]).not.toHaveProperty("failedCheck");
		expect(fake.follow).toHaveBeenCalledTimes(1);
	});

	it("asks again, with the backoff, when the CLI could not make its checks", async () => {
		const { fake, advance } = runtime({ vm: { state: "replaced" } });
		fake.follow.mockResolvedValue({
			kind: "refused",
			code: "backend_profiles_repin_unchecked",
			message: "its install could not be read",
		});
		const read = vi.fn();
		const check = createBackendReleaseTracker(fake, read);

		await check();
		await vi.waitFor(() => expect(read).toHaveBeenCalled());
		expect((await check())[0]).not.toHaveProperty("failedCheck");
		expect(fake.follow).toHaveBeenCalledTimes(1);
		advance(60 * 60_000);
		await check();
		expect(fake.follow).toHaveBeenCalledTimes(2);
	});

	it("drops a refusal once the profile pins another generation, as a pin from a terminal does", async () => {
		const { fake } = runtime({ vm: { state: "replaced" } });
		fake.follow.mockResolvedValue({
			kind: "refused",
			code: "backend_profiles_repin_other_install",
			message: "another install of Dure runs there",
		});
		const read = vi.fn();
		const check = createBackendReleaseTracker(fake, read);
		await check();
		await vi.waitFor(() => expect(read).toHaveBeenCalled());
		expect((await check())[0]?.failedCheck).toEqual({ check: "otherInstall" });

		// Pinned again, then replaced once more under the new pin.
		fake.authority.mockImplementation(async (profileId) =>
			authority(profileId, "generation-2"),
		);
		expect((await check())[0]).not.toHaveProperty("failedCheck");
		expect(fake.follow).toHaveBeenCalledTimes(2);
	});

	const GATEWAY_NOT_FOUND: DureBackendReleaseObservation = {
		state: "unreachable",
		gatewayNotFound: true,
	};
	const refused = (code: string): BackendActionOutcome => ({
		kind: "refused",
		code,
		message: "",
	});

	it("says a backend is gone only once the CLI found no Dure there", async () => {
		const { fake } = runtime({ vm: GATEWAY_NOT_FOUND });
		fake.follow.mockResolvedValue(refused("backend_profiles_repin_gone"));
		const read = vi.fn();
		const check = createBackendReleaseTracker(fake, read);

		const [first] = await check();
		expect(first?.gone).toBeUndefined();
		expect(fake.follow).toHaveBeenCalledWith("vm");
		await vi.waitFor(() => expect(read).toHaveBeenCalledTimes(1));
		const [second] = await check();
		expect(second).toMatchObject({
			observation: { state: "unreachable" },
			gone: true,
		});
		expect(fake.follow).toHaveBeenCalledTimes(1);
	});

	it("leaves a backend unreachable when the CLI could not tell, and asks again with the backoff", async () => {
		const { fake, advance } = runtime({ vm: GATEWAY_NOT_FOUND });
		fake.follow.mockResolvedValue(refused("backend_profiles_add_no_backend"));
		const read = vi.fn();
		const check = createBackendReleaseTracker(fake, read);

		await check();
		await vi.waitFor(() => expect(read).toHaveBeenCalledTimes(1));
		const [second] = await check();
		expect(second?.gone).toBeUndefined();
		expect(fake.follow).toHaveBeenCalledTimes(1);
		advance(5 * 60_000);
		await check();
		expect(fake.follow).toHaveBeenCalledTimes(2);
	});

	it("asks the CLI nothing about a server that gave no answer, and stops saying gone once it doesn't", async () => {
		const answers: Record<string, DureBackendReleaseObservation> = {
			vm: { state: "unreachable" },
		};
		const { fake, advance } = runtime(answers);
		fake.follow.mockResolvedValue(refused("backend_profiles_repin_gone"));
		const read = vi.fn();
		const check = createBackendReleaseTracker(fake, read);

		await check();
		expect(fake.follow).not.toHaveBeenCalled();
		answers.vm = GATEWAY_NOT_FOUND;
		advance(5 * 60_000);
		await check();
		await vi.waitFor(() => expect(read).toHaveBeenCalledTimes(1));
		expect((await check())[0]?.gone).toBe(true);
		// The server is off now: whether its backend is gone can't be told.
		answers.vm = { state: "unreachable" };
		advance(5 * 60_000);
		expect((await check())[0]?.gone).toBeUndefined();
		// Another computer set it up again.
		answers.vm = { state: "reported", version: "0.2.146" };
		advance(5 * 60_000);
		expect((await check())[0]?.gone).toBeUndefined();
	});

	it("pins a backend again at once when another computer set it up where it was gone", async () => {
		const answers: Record<string, DureBackendReleaseObservation> = {
			vm: GATEWAY_NOT_FOUND,
		};
		const { fake, advance } = runtime(answers);
		fake.follow.mockResolvedValue(refused("backend_profiles_repin_gone"));
		const read = vi.fn();
		const check = createBackendReleaseTracker(fake, read);
		await check();
		await vi.waitFor(() => expect(read).toHaveBeenCalledTimes(1));

		answers.vm = { state: "replaced" };
		fake.follow.mockResolvedValue({ kind: "done", version: null });
		advance(5 * 60_000);
		await check();
		expect(fake.follow).toHaveBeenCalledTimes(2);

		// Gone once more: the CLI looks again, and nothing is said before.
		await vi.waitFor(() => expect(read).toHaveBeenCalledTimes(2));
		answers.vm = GATEWAY_NOT_FOUND;
		advance(5 * 60_000);
		expect((await check())[0]?.gone).toBeUndefined();
		expect(fake.follow).toHaveBeenCalledTimes(3);
	});

	it("keeps saying a backend is gone while the CLI looks again, after an hour or when asked anew", async () => {
		const { fake, advance } = runtime({ vm: GATEWAY_NOT_FOUND });
		fake.follow.mockResolvedValue(refused("backend_profiles_repin_gone"));
		const read = vi.fn();
		const check = createBackendReleaseTracker(fake, read);
		await check();
		await vi.waitFor(() => expect(read).toHaveBeenCalledTimes(1));

		for (let minute = 0; minute < 130; minute += 1) {
			advance(60_000);
			expect((await check())[0]?.gone).toBe(true);
		}
		expect(fake.follow).toHaveBeenCalledTimes(3);

		let settle: (outcome: BackendActionOutcome) => void = () => {};
		fake.follow.mockReturnValue(
			new Promise((resolve) => {
				settle = resolve;
			}),
		);
		expect((await check(true))[0]?.gone).toBe(true);
		expect(fake.follow).toHaveBeenCalledTimes(4);
		// Its answer is another now: what the CLI can't tell isn't gone.
		settle(refused("backend_profiles_add_ssh_failed"));
		await vi.waitFor(async () =>
			expect((await check())[0]?.gone).toBeUndefined(),
		);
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

		await expect(
			createBackendReleaseTracker(fake)().then(states),
		).resolves.toEqual(["replaced"]);
		expect(fake.follow).not.toHaveBeenCalled();
	});

	it("never pins a backend again by itself while its profile pins no host key, even one that was replaced", async () => {
		const { fake, advance } = runtime({ vm: { state: "replaced" } });
		// The pin couldn't run this time: the CLI asks again with the backoff.
		fake.follow.mockResolvedValue({
			kind: "refused",
			code: "backend_profiles_repin_unchecked",
			message: "",
		});
		const read = vi.fn();
		const check = createBackendReleaseTracker(fake, read);
		await expect(check().then(states)).resolves.toEqual(["replaced"]);
		await vi.waitFor(() => expect(read).toHaveBeenCalledTimes(1));
		expect(fake.follow).toHaveBeenCalledTimes(1);

		// Then the person stopped trusting the key it pinned: the transport
		// refuses before anything connects, whether it asks the backend or
		// resolves the route.
		fake.observe.mockResolvedValue({ state: "notPinned" });
		for (const pass of [0, 1, 2]) {
			advance(60 * 60_000);
			if (pass === 2)
				fake.authority.mockImplementation(async () => {
					throw new DureBackendRequestError(
						"backend_transport_host_key_not_pinned",
						"backend profile pins no host key",
						{ kind: "transport" },
					);
				});
			await expect(check().then(states)).resolves.toEqual(["notPinned"]);
		}
		expect(fake.follow).toHaveBeenCalledTimes(1);
	});

	it("shares one pass between overlapping checks", async () => {
		const { fake } = runtime({ vm: { state: "unreported" } });
		const check = createBackendReleaseTracker(fake);

		const [first, second] = await Promise.all([check(), check()]);
		expect(first).toBe(second);
		expect(fake.profiles).toHaveBeenCalledTimes(1);
	});
});

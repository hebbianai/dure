import { invoke } from "@tauri-apps/api/core";
import { describe, expect, it, vi } from "vitest";
import {
	type DureBackendProfileSummary,
	listDureBackendProfiles,
	listDureBackendProfilesIfAny,
	hostBackend,
	resolveSshHostDureBackendRouteAuthority,
	sshHostIdsByProfile,
	sshHostOfProfile,
} from "@/lib/ipc/dureBackendProfiles";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import type { SshHostConfig } from "@/types";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

function route(
	profileId: string,
	remote?: { host: string; port: number; user: string },
): DureBackendRouteAuthorityV1 {
	return {
		schemaVersion: 1,
		profileId,
		revision: `sha256:${"a".repeat(64)}`,
		backend: { id: `backend-${profileId}`, generation: "generation-a" },
		target: remote
			? { source: "ssh", hostId: profileId, remote }
			: { source: "local", hostId: "local" },
	};
}

const hosts: SshHostConfig[] = [
	{
		id: "host-a",
		name: "A",
		host: "a.example.test",
		port: 22,
		user: "dure",
		auth: "auto",
	},
	{
		id: "host-b",
		name: "B",
		host: "b.example.test",
		port: 2222,
		user: "dure",
		auth: "auto",
	},
];

const A = { host: "a.example.test", port: 22, user: "dure" };
const B = { host: "b.example.test", port: 2222, user: "dure" };

function sshProfile(
	id: string,
	remote: { host: string; port: number; user: string },
	{ appHostId, ...overrides }: Partial<DureBackendProfileSummary> & {
		/** The Host it was pinned for. */
		appHostId?: string;
	} = {},
) {
	return testDureBackendProfile(id, "ssh", {
		target: {
			source: "ssh",
			hostId: id,
			...(appHostId === undefined ? {} : { appHostId }),
			remote,
		},
		...overrides,
	});
}

function runtime(
	profiles: DureBackendProfileSummary[],
	routes: Record<string, DureBackendRouteAuthorityV1 | Error>,
) {
	return {
		profiles: async () => profiles,
		resolve: vi.fn(async (profileId: string | undefined) => {
			const resolved = routes[profileId ?? ""];
			if (!resolved || resolved instanceof Error) throw resolved;
			return resolved;
		}),
	};
}

describe("SSH Host backend routes", () => {
	it("finds the SSH profile whose transport reaches the Host", async () => {
		const serving = route("profile-b", B);
		const backends = runtime(
			[
				testDureBackendProfile("local", "local", { default: true }),
				sshProfile("profile-a", A),
				sshProfile("profile-b", B),
				sshProfile("profile-broken", { ...A, user: "other" }),
			],
			{
				local: route("local"),
				"profile-a": route("profile-a", A),
				"profile-b": serving,
				"profile-broken": new Error("backend_transport_profile_invalid"),
			},
		);

		await expect(
			resolveSshHostDureBackendRouteAuthority("host-b", hosts, backends),
		).resolves.toEqual(serving);
		// Only the profile that serves the Host is asked for its route.
		expect(backends.resolve.mock.calls).toEqual([["profile-b"]]);
	});

	it("finds nothing for an unserved Host or a Host two profiles reach", async () => {
		const twoForA = runtime(
			[
				sshProfile("profile-a", A, { default: true }),
				sshProfile("profile-a2", A),
			],
			{
				"profile-a": route("profile-a", A),
				"profile-a2": route("profile-a2", A),
			},
		);

		await expect(
			resolveSshHostDureBackendRouteAuthority("host-b", hosts, twoForA),
		).resolves.toBeUndefined();
		await expect(
			resolveSshHostDureBackendRouteAuthority("host-a", hosts, twoForA),
		).resolves.toBeUndefined();
	});

	it("takes the profile pinned for a Host over others at its address", async () => {
		const pinned = route("profile-pinned", A);
		const backends = runtime(
			[
				sshProfile("profile-old", A),
				sshProfile("profile-pinned", A, { appHostId: "host-a" }),
			],
			{ "profile-old": route("profile-old", A), "profile-pinned": pinned },
		);

		await expect(
			resolveSshHostDureBackendRouteAuthority("host-a", hosts, backends),
		).resolves.toEqual(pinned);
		expect(backends.resolve.mock.calls).toEqual([["profile-pinned"]]);
	});

	it("serves each of two Hosts at one address by the profile pinned for it, and neither by the other's", async () => {
		const twin: SshHostConfig = { ...hosts[0], id: "host-a-twin", name: "A2" };
		const both = [...hosts, twin];
		const pinned = sshProfile("profile-pinned", A, { appHostId: "host-a" });
		const unlinkedRoute = route("profile-pinned", A);
		const pinnedRoute = {
			...unlinkedRoute,
			target: { ...unlinkedRoute.target, appHostId: "host-a" },
		} as DureBackendRouteAuthorityV1;
		const backends = runtime([pinned], { "profile-pinned": pinnedRoute });

		await expect(
			resolveSshHostDureBackendRouteAuthority("host-a", both, backends),
		).resolves.toEqual(pinnedRoute);
		expect(hostBackend("host-a", [pinned], both)).toEqual({
			kind: "one",
			profileId: "profile-pinned",
		});
		// The backend there is the other Host's: nothing starts through it, or
		// outside it, for this one.
		backends.resolve.mockClear();
		await expect(
			resolveSshHostDureBackendRouteAuthority("host-a-twin", both, backends),
		).rejects.toMatchObject({ code: "backend_host_shared" });
		expect(backends.resolve).not.toHaveBeenCalled();
		expect(hostBackend("host-a-twin", [pinned], both)).toEqual({
			kind: "shared",
			twinHostId: "host-a",
		});

		// Set up for both, each has its own.
		const second = sshProfile("profile-twin", A, { appHostId: "host-a-twin" });
		expect(
			["host-a", "host-a-twin"].map((id) => hostBackend(id, [pinned, second], both)),
		).toEqual([
			{ kind: "one", profileId: "profile-pinned" },
			{ kind: "one", profileId: "profile-twin" },
		]);

		// One pinned before Hosts were recorded could be either's.
		const old = sshProfile("profile-old", A);
		await expect(
			resolveSshHostDureBackendRouteAuthority("host-a", both, runtime([old], {})),
		).rejects.toMatchObject({ code: "backend_host_shared" });
		expect(hostBackend("host-a", [old], both)).toEqual({
			kind: "shared",
			twinHostId: "host-a-twin",
		});
		// No backend at that address: nothing shared.
		expect(hostBackend("host-a", [sshProfile("profile-b", B)], both)).toEqual({
			kind: "none",
		});
	});

	it("starts nothing when the route it got is shown on another Host than the one chosen", async () => {
		// The link is rewritten, or can't be read, between the catalog and the
		// route.
		const both = [...hosts, { ...hosts[0], id: "host-a-twin", name: "A2" }];
		const pinned = sshProfile("profile-pinned", A, { appHostId: "host-a" });
		const read = route("profile-pinned", A);
		const linkedTo = (appHostId: string) => ({
			...read,
			target: { ...read.target, appHostId },
		});
		const resolved = (answer: DureBackendRouteAuthorityV1) =>
			resolveSshHostDureBackendRouteAuthority(
				"host-a",
				both,
				runtime([pinned], { "profile-pinned": answer }),
			);

		for (const answer of [read, linkedTo("host-a-twin")]) {
			await expect(resolved(answer)).rejects.toMatchObject({
				code: "backend_transport_authority_changed",
			});
		}
		const right = linkedTo("host-a");
		await expect(resolved(right)).resolves.toEqual(right);
	});

	it.each([
		["was removed", "host-gone"],
		["has another address now", "host-b"],
	])(
		"refuses on both Hosts at a backend's address when the Host it was pinned for %s",
		async (_why, appHostId) => {
			const both = [...hosts, { ...hosts[0], id: "host-a-twin", name: "A2" }];
			const left = sshProfile("profile-left", A, { appHostId });
			const backends = runtime([left], { "profile-left": route("profile-left", A) });
			for (const [id, twinHostId] of [
				["host-a", "host-a-twin"],
				["host-a-twin", "host-a"],
			]) {
				expect(hostBackend(id, [left], both)).toEqual({ kind: "shared", twinHostId });
				await expect(
					resolveSshHostDureBackendRouteAuthority(id, both, backends),
				).rejects.toMatchObject({ code: "backend_host_shared" });
			}
			expect(backends.resolve).not.toHaveBeenCalled();
		},
	);

	it("lists the Host of each profile that has one, by the profile's ID", () => {
		const profiles = [
			testDureBackendProfile("local", "local"),
			// Each is called what the other Host is.
			sshProfile("host-b", A, { appHostId: "host-a" }),
			sshProfile("host-a", B, { appHostId: "host-b" }),
			sshProfile("profile-gone", B, { appHostId: "host-gone" }),
		];
		expect([...sshHostIdsByProfile(profiles, hosts)]).toEqual([
			["host-b", "host-a"],
			["host-a", "host-b"],
		]);
	});

	it("gives a pinned profile no Host once their addresses differ", () => {
		const moved = sshProfile("profile-pinned", { ...A, port: 2200 }, { appHostId: "host-a" });
		const old = sshProfile("profile-old", A);

		expect(sshHostOfProfile(moved, [moved, old], hosts)).toBeUndefined();
		// The Host is then reached as before the link: by its address.
		expect(sshHostOfProfile(old, [moved, old], hosts)?.id).toBe("host-a");
		// Nor is it the Host's that has the earlier address now.
		const successor: SshHostConfig = { ...hosts[0], id: "host-successor", port: 2200 };
		expect(sshHostIdsByProfile([moved], [...hosts, successor]).size).toBe(0);
		// A profile pinned for a Host that is gone has none.
		const gone = sshProfile("profile-gone", B, { appHostId: "host-gone" });
		expect(sshHostOfProfile(gone, [gone], hosts)).toBeUndefined();
	});

	it("rejects for a Host whose pinned backend dials its earlier address, never finding none", async () => {
		const moved = sshProfile("profile-pinned", { ...A, port: 2200 }, { appHostId: "host-a" });
		const backends = runtime([moved], { "profile-pinned": route("profile-pinned", A) });

		await expect(
			resolveSshHostDureBackendRouteAuthority("host-a", hosts, backends),
		).rejects.toMatchObject({ code: "backend_host_moved" });
		expect(backends.resolve).not.toHaveBeenCalled();
		expect(hostBackend("host-a", [moved], hosts)).toEqual({
			kind: "moved",
			profileId: "profile-pinned",
		});
	});

	it("answers what runs on each Host by one rule", () => {
		const pinned = sshProfile("profile-pinned", A, { appHostId: "host-a" });
		const old = sshProfile("profile-old", B);
		const twinOld = sshProfile("profile-old-2", B);

		expect(hostBackend("host-a", [pinned], hosts)).toEqual({
			kind: "one",
			profileId: "profile-pinned",
		});
		expect(hostBackend("host-b", [pinned, old, twinOld], hosts)).toEqual({
			kind: "ambiguous",
			profileIds: ["profile-old", "profile-old-2"],
		});
		expect(hostBackend("host-b", [pinned], hosts)).toEqual({ kind: "none" });
	});

	it("says why the Host's backend has no route instead of finding nothing", async () => {
		const broken = Object.assign(new Error("the pinned keys are gone"), {
			code: "backend_transport_reference_unavailable",
		});
		const backends = runtime([sshProfile("profile-b", B)], {
			"profile-b": broken,
		});

		await expect(
			resolveSshHostDureBackendRouteAuthority("host-b", hosts, backends),
		).rejects.toBe(broken);
	});

	it("finds nothing on a computer that has no profile catalog yet", async () => {
		const backends = {
			...runtime([], {}),
			profiles: async () => {
				throw { code: "backend_transport_profile_unavailable", message: "gone" };
			},
		};
		await expect(
			resolveSshHostDureBackendRouteAuthority("host-b", hosts, backends),
		).resolves.toBeUndefined();

		const unreadable = {
			code: "backend_transport_profile_invalid",
			message: "the backend profile catalog is invalid",
		};
		await expect(
			resolveSshHostDureBackendRouteAuthority("host-b", hosts, {
				...backends,
				profiles: async () => {
					throw unreadable;
				},
			}),
		).rejects.toBe(unreadable);
	});
});

describe("listDureBackendProfiles", () => {
	const entry = {
		id: "build-vm",
		default: false,
		kind: "ssh",
		target: { source: "ssh", hostId: "build-vm", remote: B },
		missingCapabilities: ["agent_manager.v1"],
		protocolSupported: true,
		takesFolderAnswers: true,
		offersProviderChoice: true,
		storesWorkLevels: true,
		offersWorkLevelChoice: true,
	};

	it("reads what each profile's backend lacks of what the app asks for", async () => {
		vi.mocked(invoke).mockResolvedValueOnce({
			schemaVersion: 1,
			profiles: [entry],
		});
		await expect(listDureBackendProfiles()).resolves.toEqual([entry]);
	});

	it("offers both resume choices on compatible hosts and saves only on this computer", async () => {
		const support = { offersResumeChoice: true, remembersResumeChoice: true } as const;
		vi.mocked(invoke).mockResolvedValueOnce({
			schemaVersion: 1,
			profiles: [
				testDureBackendProfile("local", "local", support),
				{ ...entry, ...support },
				{ ...entry, ...support, id: "older", protocolSupported: false },
			],
		});
		const [local, remote, older] = await listDureBackendProfiles();
		expect(local).toMatchObject(support);
		expect(remote.offersResumeChoice).toBe(true);
		expect(remote.remembersResumeChoice).toBeUndefined();
		expect(older.offersResumeChoice).toBeUndefined();
		expect(older.remembersResumeChoice).toBeUndefined();
	});

	it("requires the start capability in addition to a compatible Auto host", async () => {
		vi.mocked(invoke).mockResolvedValueOnce({
			schemaVersion: 1,
			profiles: [
				{ ...entry, offersWorkLevelChoice: undefined },
				{ ...entry, id: "second", protocolSupported: false },
				{ ...entry, id: "third", offersProviderChoice: false },
			],
		});
		const profiles = await listDureBackendProfiles();
		expect(profiles.map((profile) => profile.offersWorkLevelChoice)).toEqual([undefined, undefined, undefined]);
		expect(profiles[0].storesWorkLevels).toBe(true);
	});

	it("offers a queued kind only on the compatible host that declared both choices", async () => {
		const queued = { ...entry, offersQueuedWorkLevelChoice: true };
		vi.mocked(invoke).mockResolvedValueOnce({
			schemaVersion: 1,
			profiles: [
				queued,
				{ ...entry, id: "direct" },
				{ ...entry, id: "invalid", offersQueuedWorkLevelChoice: "true" },
				{ ...queued, id: "older", offersWorkLevelChoice: false },
				{ ...queued, id: "manual", offersProviderChoice: false },
				{ ...queued, id: "different", protocolSupported: false },
			],
		});
		const [capable, ...others] = await listDureBackendProfiles();
		expect(capable).toEqual(queued);
		expect(others[0].offersWorkLevelChoice).toBe(true);
		for (const profile of others)
			expect(profile.offersQueuedWorkLevelChoice).toBeUndefined();
	});

	it.each([undefined, false, "true"])("requires a compatible profile and explicit work level storage, received %s", async (flag) => {
		vi.mocked(invoke).mockResolvedValueOnce({
			schemaVersion: 1,
			profiles: [{ ...entry, storesWorkLevels: flag }, { ...entry, id: "other", protocolSupported: false }],
		});
		const profiles = await listDureBackendProfiles();
		expect(profiles.map((profile) => profile.storesWorkLevels)).toEqual([undefined, undefined]);
	});

	it.each([undefined, false, "true"])("requires explicit support for Auto, received %s", async (flag) => {
		vi.mocked(invoke).mockResolvedValueOnce({
			schemaVersion: 1,
			profiles: [{ ...entry, offersProviderChoice: flag }],
		});
		const [profile] = await listDureBackendProfiles();
		expect(profile.offersProviderChoice).toBeUndefined();
		expect(profile.missingCapabilities).toEqual(entry.missingCapabilities);
	});

	it("reads the Host a profile was pinned for", async () => {
		const linked = {
			...entry,
			target: { ...entry.target, appHostId: "ssh-V1StGXR8_Z5jdHi6B-myT" },
		};
		vi.mocked(invoke).mockResolvedValueOnce({
			schemaVersion: 1,
			profiles: [linked],
		});
		await expect(listDureBackendProfiles()).resolves.toEqual([linked]);
	});

	it("reads the update another computer made that the profile followed by itself", async () => {
		const followed = {
			...entry,
			lastAutomaticRepin: { toRelease: "0.2.141", atMs: 1_765_000_000_000 },
		};
		vi.mocked(invoke).mockResolvedValueOnce({
			schemaVersion: 1,
			profiles: [followed],
		});
		await expect(listDureBackendProfiles()).resolves.toEqual([followed]);
		for (const note of [
			"0.2.141",
			{ toRelease: "0.2", atMs: 1_765_000_000_000 },
			{ toRelease: "0.2.141", atMs: 0 },
			{ toRelease: "0.2.141", atMs: 1.5 },
			{ toRelease: "0.2.141" },
		]) {
			vi.mocked(invoke).mockResolvedValueOnce({
				schemaVersion: 1,
				profiles: [{ ...entry, lastAutomaticRepin: note }],
			});
			await expect(listDureBackendProfiles()).rejects.toThrow(
				"backend_profiles_response_invalid",
			);
		}
	});

	it("reads the catalog again when the CLI replaced it during the read", async () => {
		vi.mocked(invoke)
			.mockRejectedValueOnce({
				code: "backend_transport_profile_changed",
				message: "the backend profile catalog changed while it was read",
			})
			.mockResolvedValueOnce({ schemaVersion: 1, profiles: [entry] });
		await expect(listDureBackendProfiles()).resolves.toEqual([entry]);

		vi.mocked(invoke).mockRejectedValueOnce({
			code: "backend_transport_profile_unavailable",
			message: "missing",
		});
		await expect(listDureBackendProfiles()).rejects.toMatchObject({
			code: "backend_transport_profile_unavailable",
		});
	});

	it("is empty only for a computer without a catalog, never for one that can't be read (#4302)", async () => {
		vi.mocked(invoke).mockRejectedValueOnce({
			code: "backend_transport_profile_unavailable",
			message: "missing",
		});
		await expect(listDureBackendProfilesIfAny()).resolves.toEqual([]);

		const unreadable = {
			code: "backend_transport_profile_unreadable",
			message: "the backend profile catalog could not be read",
		};
		vi.mocked(invoke).mockClear().mockRejectedValueOnce(unreadable);
		await expect(listDureBackendProfilesIfAny()).rejects.toBe(unreadable);
		expect(invoke).toHaveBeenCalledTimes(1);
	});

	it("says of a profile when its link to a Host was not read (#4302)", async () => {
		vi.mocked(invoke).mockResolvedValueOnce({
			schemaVersion: 1,
			profiles: [{ ...entry, hostLinkUnread: true }, { ...entry, id: "linked" }],
		});
		await expect(listDureBackendProfiles()).resolves.toEqual([
			{ ...entry, hostLinkUnread: true },
			{ ...entry, id: "linked" },
		]);
	});

	it("refuses a list that does not say it", async () => {
		for (const broken of [
			{ ...entry, missingCapabilities: undefined },
			{ ...entry, missingCapabilities: [""] },
			{ ...entry, protocolSupported: "yes" },
			{ ...entry, target: undefined },
			{ ...entry, target: { source: "local", hostId: "local" } },
			{ ...entry, target: { ...entry.target, appHostId: "" } },
			{ ...entry, target: { ...entry.target, appHostId: "ssh.host" } },
			{ ...entry, target: { ...entry.target, appHostId: 7 } },
		]) {
			vi.mocked(invoke).mockResolvedValueOnce({
				schemaVersion: 1,
				profiles: [broken],
			});
			await expect(listDureBackendProfiles()).rejects.toThrow(
				"backend_profiles_response_invalid",
			);
		}
	});
});

import { afterEach, describe, expect, it, vi } from "vitest";
import {
	backendsLosingTheirKey,
	forgetSshHostBackendProfile,
	messagesStoppedWithHost,
	planSshHostRemoval,
	sshHostHasBackendProfile,
} from "@/lib/agents/sshHostRemovalPlan";
import { removeDureBackendProfile } from "@/lib/ipc/dureBackendActions";
import type { ClientLinkConsentsV1 } from "@/lib/ipc/dureClientLinkConsents";
import { useRemovedHostsStore } from "@/lib/settings/removedHosts";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";
import { useStore } from "@/store";
import type { SshHostConfig } from "@/types";

const catalog = vi.hoisted(() => ({ profiles: [] as unknown[] }));
vi.mock("@/lib/ipc/dureBackendProfiles", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/dureBackendProfiles")>()),
	listDureBackendProfilesIfAny: async () => catalog.profiles,
}));
vi.mock("@/lib/ipc/dureBackendActions", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/dureBackendActions")>()),
	removeDureBackendProfile: vi.fn(),
}));
vi.mock("@/lib/platform/backendCompatibilityStore", () => ({
	recheckBackends: vi.fn(),
}));
const consents = vi.hoisted(() => ({ read: vi.fn() }));
vi.mock("@/lib/ipc/dureClientLinkConsents", () => ({
	readClientLinkConsents: consents.read,
}));

const host = (id: string, name: string): SshHostConfig => ({
	id,
	name,
	host: "build.example.test",
	port: 22,
	user: "dure",
	auth: "auto",
});

const profile = (id: string, hostId?: string) =>
	testDureBackendProfile(id, "ssh", {
		target: {
			source: "ssh",
			hostId: id,
			...(hostId === undefined ? {} : { appHostId: hostId }),
			remote: { host: "build.example.test", port: 22, user: "dure" },
		},
	});

afterEach(() => {
	useStore.setState({ sshHosts: [] });
	useRemovedHostsStore.setState({ messages: {}, keys: {} });
	catalog.profiles = [];
});

describe("the backend profile removing a Host takes", () => {
	it("its own, also where another Host has its address; never one it shares unpinned", async () => {
		useStore.setState({
			sshHosts: [host("ssh-build", "Build"), host("ssh-build-2", "Build 2")],
		});
		catalog.profiles = [profile("build", "ssh-build")];
		expect(await sshHostHasBackendProfile("ssh-build")).toBe(true);
		// The twin's address reaches it, but it was pinned for the other Host.
		expect(await sshHostHasBackendProfile("ssh-build-2")).toBe(false);

		// Pinned for neither: the Host left would still reach it.
		catalog.profiles = [profile("old")];
		expect(await sshHostHasBackendProfile("ssh-build")).toBe(false);
	});

	it("the one its address reaches, when it is the only Host there", async () => {
		useStore.setState({ sshHosts: [host("ssh-build", "Build")] });
		catalog.profiles = [profile("old")];
		expect(await sshHostHasBackendProfile("ssh-build")).toBe(true);
	});
});

describe("the messages that stop when a Host is removed", () => {
	const read = (
		holds: boolean,
		alsoFor?: readonly string[],
		keyUsable = true,
	): ClientLinkConsentsV1 => ({
		asks: "presence",
		keyUsable,
		consents: [
			{
				profileId: "build",
				scope: "any",
				grantedVia: "presence",
				grantedAtMs: 1,
				holds,
				...(alsoFor ? { alsoFor } : {}),
			},
		],
		relays: null,
	});

	it("are those on through it, for the other Hosts of its backend too", async () => {
		useStore.setState({
			sshHosts: [host("ssh-build", "Build"), host("ssh-build-2", "Build 2")],
		});
		catalog.profiles = [
			profile("build", "ssh-build"),
			profile("build-2", "ssh-build-2"),
		];
		consents.read.mockResolvedValue(read(true, ["build-2", "unlisted"]));
		expect(await messagesStoppedWithHost("ssh-build")).toEqual([
			"Build 2",
			"unlisted",
		]);
		// On through the other Host: they go on.
		expect(await messagesStoppedWithHost("ssh-build-2")).toBeUndefined();
		consents.read.mockResolvedValue(read(true));
		expect(await messagesStoppedWithHost("ssh-build")).toEqual([]);
	});

	it("are none while another Host of its backend has them on too", async () => {
		useStore.setState({
			sshHosts: [host("ssh-build", "Build"), host("ssh-build-2", "Build 2")],
		});
		catalog.profiles = [
			profile("build", "ssh-build"),
			profile("build-2", "ssh-build-2"),
		];
		const both = read(true, ["build-2"]);
		consents.read.mockResolvedValue({
			...both,
			consents: [
				...both.consents,
				{ ...both.consents[0], profileId: "build-2", alsoFor: ["build"] },
			],
		});
		vi.mocked(removeDureBackendProfile).mockResolvedValue({ kind: "done", version: null });
		expect(await messagesStoppedWithHost("ssh-build")).toBeUndefined();
		await forgetSshHostBackendProfile(planSshHostRemoval("ssh-build"));
		expect(useRemovedHostsStore.getState().messages).toEqual({});
	});

	it("are said on the other Hosts' rows once it is removed, and only when it was the one they were on through", async () => {
		useStore.setState({
			sshHosts: [host("ssh-build", "Build"), host("ssh-build-2", "Build 2")],
		});
		catalog.profiles = [
			profile("build", "ssh-build"),
			profile("build-2", "ssh-build-2"),
		];
		consents.read.mockResolvedValue(read(true, ["build-2"]));
		const remove = async (hostId: string, kind: "done" | "refused") => {
			vi.mocked(removeDureBackendProfile).mockResolvedValue(
				kind === "done"
					? { kind, version: null }
					: { kind, code: "backend_profiles_remove_failed", message: "" },
			);
			await forgetSshHostBackendProfile(planSshHostRemoval(hostId));
			return useRemovedHostsStore.getState().messages;
		};
		expect(await remove("ssh-build-2", "done")).toEqual({});
		// Still there: nothing stopped.
		expect(await remove("ssh-build", "refused")).toEqual({});
		expect(await remove("ssh-build", "done")).toEqual({ "build-2": "Build" });
		// The reason goes with the Host it is about: one added later under the
		// same profile ID starts without it.
		consents.read.mockResolvedValue(read(false));
		expect(await remove("ssh-build-2", "done")).toEqual({});
	});

	it("are none while none hold, or this computer's backend doesn't say", async () => {
		useStore.setState({ sshHosts: [host("ssh-build", "Build")] });
		catalog.profiles = [profile("build", "ssh-build")];
		for (const none of [read(false), read(true, [], false)]) {
			consents.read.mockResolvedValue(none);
			expect(await messagesStoppedWithHost("ssh-build")).toBeUndefined();
		}
		consents.read.mockRejectedValue(new Error("down"));
		expect(await messagesStoppedWithHost("ssh-build")).toBeUndefined();
	});
});

describe("the backends that lose their key when a Host is removed", () => {
	const key = (onlyKeyOfProfiles: string[]) => ({
		name: "build.example.test",
		keyType: "ssh-ed25519",
		fingerprint: "SHA256:x",
		via: "app",
		at: "2026-12-19T00:00:00Z",
		hostId: "ssh-build",
		pinnedByProfiles: ["build", "build-2", "old"],
		onlyKeyOfProfiles,
	});

	it("are those that pin no other key, by their Hosts' names, and never its own", async () => {
		useStore.setState({
			sshHosts: [host("ssh-build", "Build"), host("ssh-build-2", "Build 2")],
		});
		catalog.profiles = [
			profile("build", "ssh-build"),
			profile("build-2", "ssh-build-2"),
		];
		expect(
			await backendsLosingTheirKey("ssh-build", [key(["build", "build-2", "old"]), key(["build-2"])]),
		).toEqual([
			{ profileId: "build-2", name: "Build 2" },
			{ profileId: "old", name: "old" },
		]);
		expect(await backendsLosingTheirKey("ssh-build", [key([])])).toEqual([]);
		expect(await backendsLosingTheirKey("ssh-build", [])).toEqual([]);
	});
});

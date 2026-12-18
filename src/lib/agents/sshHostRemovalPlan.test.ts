import { afterEach, describe, expect, it, vi } from "vitest";
import { sshHostHasBackendProfile } from "@/lib/agents/sshHostRemovalPlan";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";
import { useStore } from "@/store";
import type { SshHostConfig } from "@/types";

const catalog = vi.hoisted(() => ({ profiles: [] as unknown[] }));
vi.mock("@/lib/ipc/dureBackendProfiles", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/dureBackendProfiles")>()),
	listDureBackendProfilesIfAny: async () => catalog.profiles,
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

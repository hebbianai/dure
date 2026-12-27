import { afterEach, describe, expect, it, vi } from "vitest";
import {
	assertSshHostRemovalBackends,
	forgetSshHostBackendProfile,
	messagesStoppedWithHost,
	planSshHostRemoval,
	readSshHostRemovalPlan,
	sshHostHasBackendProfile,
	sshHostRemovalSessionCount,
} from "@/lib/agents/sshHostRemovalPlan";
import { removeDureBackendProfile } from "@/lib/ipc/dureBackendActions";
import { t } from "@/lib/i18n";
import type { ClientLinkConsentsV1 } from "@/lib/ipc/dureClientLinkConsents";
import { useStoppedMessagesStore } from "@/lib/settings/stoppedMessages";
import { agentFixture } from "@/test/agentFixtures";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";
import { useStore } from "@/store";
import type { SshHostConfig } from "@/types";

const platform = vi.hoisted(() => ({ hasBackends: true }));
vi.mock("@/lib/platform/backendHostRows", () => ({
	hostsCanHaveBackends: () => platform.hasBackends,
}));
const catalog = vi.hoisted(() => ({
	profiles: [] as unknown[],
	/** What the next read alone answers. */
	once: undefined as unknown[] | undefined,
	unreadable: false,
	reads: 0,
}));
vi.mock("@/lib/ipc/dureBackendProfiles", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/dureBackendProfiles")>()),
	listDureBackendProfilesIfAny: async () => {
		catalog.reads += 1;
		if (catalog.unreadable) throw new Error("catalog unreadable");
		const { once, profiles } = catalog;
		catalog.once = undefined;
		return once ?? profiles;
	},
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
	useStore.setState({ sshHosts: [], agents: [] });
	useStoppedMessagesStore.setState({ hosts: {} });
	catalog.profiles = [];
	catalog.once = undefined;
	catalog.unreadable = false;
	catalog.reads = 0;
	platform.hasBackends = true;
});

describe("the Chat agents removing a Host takes", () => {
	const chat = (id: string, backendProfileId: string) =>
		agentFixture({
			id,
			projectId: id,
			sessionId: id,
			sessionKind: "ssh",
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId,
				interactionSessionId: `interaction-${id}`,
			},
		});
	const arrange = () => {
		useStore.setState({
			sshHosts: [host("ssh-build", "Build"), host("ssh-build-2", "Build 2")],
			agents: [chat("there", "build"), chat("elsewhere", "build-2")],
		});
		catalog.profiles = [
			profile("build", "ssh-build"),
			profile("build-2", "ssh-build-2"),
		];
	};

	it("are named and counted in the plan the confirmation shows", async () => {
		arrange();
		const plan = await readSshHostRemovalPlan("ssh-build");
		expect(plan.agents.map(({ id }) => id)).toEqual(["there"]);
		expect(plan.scope.agents.map(({ id }) => id)).toEqual(["there"]);
		expect(sshHostRemovalSessionCount(plan)).toBe(1);
	});

	it("are not left out silently while the profiles can't be read: there is no plan", async () => {
		arrange();
		catalog.unreadable = true;
		await expect(readSshHostRemovalPlan("ssh-build")).rejects.toThrow("unreadable");
	});

	it("need no profiles read for the question where every agent's place is known", async () => {
		arrange();
		useStore.setState({ agents: [chat("here", "local")] });
		catalog.unreadable = true;
		const plan = await readSshHostRemovalPlan("ssh-build");
		expect(plan.agents).toEqual([]);
		expect(catalog.reads).toBe(0);
	});

	it.each([
		["no agent", []],
		["an agent only the profiles place", [chat("there", "build")]],
	])("refuse the removal while the profiles or their links can't be read, with %s (#4302)", async (_who, agents) => {
		arrange();
		useStore.setState({ agents });
		const plan = await readSshHostRemovalPlan("ssh-build");
		await expect(assertSshHostRemovalBackends(plan)).resolves.toBeUndefined();

		const linked = catalog.profiles;
		catalog.profiles = [
			{ ...profile("build"), hostLinkUnread: true },
			profile("build-2", "ssh-build-2"),
		];
		await expect(assertSshHostRemovalBackends(plan)).rejects.toThrow(
			t("ssh.removeHost.linksUnread"),
		);
		catalog.profiles = linked;
		catalog.unreadable = true;
		await expect(assertSshHostRemovalBackends(plan)).rejects.toThrow("unreadable");
	});

	it("are read once more when their links were being written just then (#4302)", async () => {
		arrange();
		catalog.once = [{ ...profile("build"), hostLinkUnread: true }];
		const plan = await readSshHostRemovalPlan("ssh-build");
		expect(plan.agents.map(({ id }) => id)).toEqual(["there"]);
		expect(catalog.reads).toBe(2);
	});

	it("don't keep a Host in the Windows app, which has no backend profiles to read (#4302)", async () => {
		arrange();
		useStore.setState({ agents: [] });
		platform.hasBackends = false;
		// The app there has no such command, so any read fails.
		catalog.unreadable = true;
		const plan = await readSshHostRemovalPlan("ssh-build");
		await expect(assertSshHostRemovalBackends(plan)).resolves.toBeUndefined();
	});

	it("are not looked for by address alone while the links can't be read: there is no plan (#4302)", async () => {
		arrange();
		catalog.profiles = [{ ...profile("build"), hostLinkUnread: true }];
		await expect(readSshHostRemovalPlan("ssh-build")).rejects.toThrow(
			t("ssh.removeHost.linksUnread"),
		);
	});

	it("are those of the very profile the removal deletes, also when it was pinned at the Host's earlier address", async () => {
		arrange();
		const edited = { ...host("ssh-build", "Build"), port: 2200 };
		// The second Host has the address the first one had.
		for (const sshHosts of [[edited], [edited, host("ssh-build-2", "Build 2")]]) {
			useStore.setState({ sshHosts });
			const plan = await readSshHostRemovalPlan("ssh-build");
			expect(plan.agents.map(({ id }) => id)).toEqual(["there"]);
			expect(sshHostRemovalSessionCount(plan)).toBe(1);
			await expect(assertSshHostRemovalBackends(plan)).resolves.toBeUndefined();

			consents.read.mockRejectedValue(new Error("down"));
			vi.mocked(removeDureBackendProfile)
				.mockReset()
				.mockResolvedValue({ kind: "done", version: null });
			await forgetSshHostBackendProfile(plan);
			expect(vi.mocked(removeDureBackendProfile).mock.calls).toEqual([["build"]]);
		}
		expect(
			(await readSshHostRemovalPlan("ssh-build-2")).agents.map(({ id }) => id),
		).toEqual(["elsewhere"]);
	});

	it("refuse the removal once another profile became the Host's, which it would delete unasked", async () => {
		arrange();
		catalog.profiles = [profile("build-2", "ssh-build-2")];
		const plan = await readSshHostRemovalPlan("ssh-build");
		expect(plan.agents).toEqual([]);
		catalog.profiles = [profile("build-2", "ssh-build")];
		await expect(assertSshHostRemovalBackends(plan)).rejects.toMatchObject({
			code: "pane_changed",
		});
	});

	it("are the Host's only while their profile still is", async () => {
		arrange();
		const plan = await readSshHostRemovalPlan("ssh-build");
		await expect(assertSshHostRemovalBackends(plan)).resolves.toBeUndefined();
		catalog.profiles = [profile("build", "ssh-build-2")];
		await expect(assertSshHostRemovalBackends(plan)).rejects.toMatchObject({
			code: "pane_changed",
		});
		// Nor while nothing can say so.
		catalog.unreadable = true;
		await expect(assertSshHostRemovalBackends(plan)).rejects.toThrow("unreadable");
	});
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

	it("none by its address alone while the links can't be read: it may be another Host's (#4302)", async () => {
		useStore.setState({ sshHosts: [host("ssh-build", "Build")] });
		catalog.profiles = [{ ...profile("old"), hostLinkUnread: true }];
		expect(await sshHostHasBackendProfile("ssh-build")).toBe(false);
		vi.mocked(removeDureBackendProfile).mockReset();
		await forgetSshHostBackendProfile(planSshHostRemoval("ssh-build"));
		expect(removeDureBackendProfile).not.toHaveBeenCalled();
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
		expect(useStoppedMessagesStore.getState().hosts).toEqual({});
	});

	it("forgets the command messages preference only for the removed profile", async () => {
		const { notifyPrefs } = useStore.getState();
		useStore.setState({ sshHosts: [host("ssh-build", "Build")] });
		catalog.profiles = [profile("build", "ssh-build")];
		useStore.getState().setNotifyPrefs({ commandMessagesOff: ["build", "gpu"] });
		try {
			vi.mocked(removeDureBackendProfile)
				.mockResolvedValueOnce({ kind: "refused", code: "backend_profiles_remove_failed", message: "" })
				.mockResolvedValueOnce({ kind: "done", version: null });
			const plan = planSshHostRemoval("ssh-build");
			await forgetSshHostBackendProfile(plan);
			expect(useStore.getState().notifyPrefs.commandMessagesOff).toEqual(["build", "gpu"]);
			await forgetSshHostBackendProfile(plan);
			expect(useStore.getState().notifyPrefs.commandMessagesOff).toEqual(["gpu"]);
		} finally {
			useStore.setState({ notifyPrefs });
		}
	});

	it("keeps command messages off for the other Host of the backend, also one added after the switch", async () => {
		const { notifyPrefs } = useStore.getState();
		useStore.setState({ sshHosts: [host("ssh-build", "Build"), host("ssh-twin", "Twin")] });
		catalog.profiles = [profile("build", "ssh-build"), profile("twin", "ssh-twin")];
		useStore.getState().setNotifyPrefs({ commandMessagesOff: ["gpu", "build"] });
		try {
			vi.mocked(removeDureBackendProfile).mockResolvedValueOnce({ kind: "done", version: null });
			await forgetSshHostBackendProfile(planSshHostRemoval("ssh-build"));
			expect(useStore.getState().notifyPrefs.commandMessagesOff).toEqual(["gpu", "twin"]);
		} finally {
			useStore.setState({ notifyPrefs });
		}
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
			return useStoppedMessagesStore.getState().hosts;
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

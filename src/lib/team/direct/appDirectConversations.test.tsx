// @vitest-environment jsdom

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke, Channel: class {} }));

import { directConversations, useDirectConversations } from "@/lib/team/direct/appDirectConversations";
import { keptPostsOf, rememberedServers, rememberServer, useDirectMemory } from "@/lib/team/direct/directMemory";
import { personalSpace } from "@/lib/team/personalSpace";
import { useStore } from "@/store";

const ssh = (id: string, host: string) => ({
	id,
	default: false,
	kind: "ssh",
	target: { source: "ssh", hostId: `h-${id}`, remote: { host, port: 22, user: "me" } },
	missingCapabilities: [],
	protocolSupported: true,
});
const HERE = {
	id: "local",
	default: true,
	kind: "local",
	target: { source: "local", hostId: "local" },
	missingCapabilities: [],
	protocolSupported: true,
};

/** What this app has connections to; nothing while it can't be read. */
let catalog: unknown[] | undefined;
const asked: string[] = [];

beforeEach(() => {
	catalog = [HERE, ssh("build", "10.0.0.1"), ssh("unused", "10.0.0.2")];
	asked.length = 0;
	useDirectMemory.setState({ servers: {}, kept: {} }, true);
	mocks.invoke.mockImplementation(async (command: string, args?: { backend?: { profile: string } }) => {
		if (command === "dure_backend_profiles") {
			if (!catalog) throw new Error("not read");
			return { schemaVersion: 1, profiles: catalog };
		}
		if (command === "hub_personal") {
			asked.push(args?.backend?.profile ?? "none named");
			throw { code: "team_unreachable" };
		}
		return undefined;
	});
});
afterEach(() => {
	cleanup();
	directConversations().setSources([]);
});

const shown = () => renderHook(() => useDirectConversations());
const profiles = (hook: ReturnType<typeof shown>) => hook.result.current.sources.map(({ profile }) => profile);

describe("this window's list of conversations with agents", () => {
	it("asks this computer and each server whose conversations it showed before, and no other", async () => {
		rememberServer("build");
		const hook = shown();
		await vi.waitFor(() => expect(profiles(hook)).toEqual(["local", "build"]));
		await vi.waitFor(() => expect([...asked].sort()).toEqual(["build", "local"]));
	});

	it("lets go of a server once its connection is removed, and of none while the connections can't be read", async () => {
		rememberServer("build");
		const hook = shown();
		await vi.waitFor(() => expect(profiles(hook)).toEqual(["local", "build"]));
		catalog = undefined;
		await act(async () => useStore.setState({ sshHosts: [] }));
		expect(profiles(hook)).toEqual(["local", "build"]);
		expect(rememberedServers()).toEqual(["build"]);
		catalog = [HERE];
		await act(async () => useStore.setState({ sshHosts: [] }));
		await vi.waitFor(() => expect(profiles(hook)).toEqual(["local"]));
		expect(rememberedServers()).toEqual([]);
	});

	it("forgets no server and no unsent answer while no connection at all is read", async () => {
		rememberServer("build");
		keptPostsOf("build").put({ conversation: "c", clientId: "c-1", body: "B, please.", after: 0, atMs: 1 });
		const hook = shown();
		await vi.waitFor(() => expect(profiles(hook)).toEqual(["local", "build"]));
		// What a catalog that can't be opened comes to, as a missing one does.
		catalog = [];
		await act(async () => useStore.setState({ sshHosts: [] }));
		expect(profiles(hook)).toEqual(["local", "build"]);
		expect(rememberedServers()).toEqual(["build"]);
		expect(keptPostsOf("build").list()).toHaveLength(1);
	});

	it("lets go of a server whose connection was removed elsewhere, once it can't be asked", async () => {
		rememberServer("build");
		let gone = false;
		const answered = mocks.invoke.getMockImplementation();
		mocks.invoke.mockImplementation(async (command: string, args?: { operation?: string; backend?: { profile: string } }) => {
			if (command !== "hub_personal" || args?.backend?.profile !== "build" || gone) return answered?.(command, args);
			if (args.operation === "status")
				return {
					schemaVersion: 1,
					personal: {
						on: true,
						organizationId: "org-build",
						person: "prn-me",
						features: ["kept_notices.v1", "conversations.recent.v1"],
					},
				};
			return new Promise((_, reject) => setTimeout(() => reject({ code: "team_unreachable" }), 50));
		});
		const hook = shown();
		await vi.waitFor(() => expect(profiles(hook)).toEqual(["local", "build"]));
		gone = true;
		catalog = [HERE];
		await vi.waitFor(() => expect(profiles(hook)).toEqual(["local"]), { timeout: 5_000 });
		expect(rememberedServers()).toEqual([]);
	});

	it("lets go of a server whose connection was removed while it was away already", async () => {
		rememberServer("build");
		const hook = shown();
		await vi.waitFor(() =>
			expect(hook.result.current.sources).toMatchObject([
				{ profile: "local", state: "unreachable" },
				{ profile: "build", state: "unreachable" },
			]),
		);
		catalog = [HERE];
		await vi.waitFor(() => expect(profiles(hook)).toEqual(["local"]), { timeout: 4_000 });
	});

	it("reads the connections no more often than a server that is away is tried", async () => {
		rememberServer("build");
		const answered = mocks.invoke.getMockImplementation();
		let read = 0;
		mocks.invoke.mockImplementation(async (command: string, args?: unknown) => {
			if (command === "dure_backend_profiles") {
				read += 1;
				await new Promise((resolve) => setTimeout(resolve, 1));
			}
			return answered?.(command, args);
		});
		const hook = shown();
		await vi.waitFor(() =>
			expect(hook.result.current.sources).toMatchObject([{ state: "unreachable" }, { state: "unreachable" }]),
		);
		await act(() => new Promise((resolve) => setTimeout(resolve, 300)));
		// Once at first, and once for each backend that could not be asked.
		expect(read).toBeLessThanOrEqual(1 + asked.length);
	});

	it("stops telling of an unsent answer once it is kept no more", async () => {
		rememberServer("build");
		keptPostsOf("build").put({ conversation: "c", clientId: "c-1", body: "B, please.", after: 0, atMs: 1, notSent: { reason: "not_confirmed" } });
		const hook = shown();
		const told = () => hook.result.current.sources.flatMap(({ notSent }) => notSent.map(({ clientId }) => clientId));
		await vi.waitFor(() => expect(told()).toEqual(["c-1"]));
		act(() => keptPostsOf("build").drop("c-1"));
		expect(told()).toEqual([]);
	});

	it("shows this computer's while the connections can't be read, and the servers' once they can", async () => {
		rememberServer("build");
		catalog = undefined;
		const hook = shown();
		await vi.waitFor(() => expect(profiles(hook)).toEqual(["local"]));
		catalog = [HERE, ssh("build", "10.0.0.1")];
		await vi.waitFor(() => expect(profiles(hook)).toEqual(["local", "build"]), { timeout: 5_000 });
	});

	it("asks nothing once no screen shows it, also of what could not be read", async () => {
		vi.useFakeTimers();
		try {
			catalog = undefined;
			const hook = shown();
			const pass = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
			await pass(0);
			expect(asked).toEqual(["local"]);
			// Both the backend and the connections are asked again on their own.
			mocks.invoke.mockClear();
			await pass(2_000);
			expect(new Set(mocks.invoke.mock.calls.map(([command]) => command))).toEqual(
				new Set(["dure_backend_profiles", "hub_personal"]),
			);
			hook.unmount();
			mocks.invoke.mockClear();
			await act(async () => useStore.setState({ sshHosts: [] }));
			await pass(60 * 60_000);
			expect(mocks.invoke).not.toHaveBeenCalled();
		} finally {
			vi.useRealTimers();
		}
	});

	it("notifies personalSpace only when this computer's workspace opens, not a server's", async () => {
		rememberServer("build");
		const opened = vi.spyOn(personalSpace, "opened").mockImplementation(() => {});
		const answered = mocks.invoke.getMockImplementation();
		mocks.invoke.mockImplementation(async (command: string, args?: { operation?: string; backend?: { profile: string } }) => {
			if (command === "hub_personal" && args?.operation === "status") {
				const profile = args.backend?.profile;
				if (profile === "build") {
					return {
						schemaVersion: 1,
						personal: {
							on: false,
							organizationId: "org-build",
							person: "prn-build",
							features: ["kept_notices.v1", "conversations.recent.v1"],
						},
					};
				}
				if (profile === "local") {
					return {
						schemaVersion: 1,
						personal: {
							on: false,
							organizationId: "org-local",
							person: "prn-local",
							features: ["kept_notices.v1", "conversations.recent.v1"],
						},
					};
				}
			}
			if (command === "hub_personal") return new Promise(() => {});
			return answered?.(command, args);
		});
		try {
			const hook = shown();
			await vi.waitFor(() =>
				expect(opened).toHaveBeenCalledWith(expect.objectContaining({ organization: "org-local", person: "prn-local" })),
			);
			expect(opened).not.toHaveBeenCalledWith(expect.objectContaining({ organization: "org-build" }));
			hook.unmount();
		} finally {
			opened.mockRestore();
		}
	});
});

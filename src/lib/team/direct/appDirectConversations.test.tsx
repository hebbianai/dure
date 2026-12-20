// @vitest-environment jsdom

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke, Channel: class {} }));

import { directConversations, useDirectConversations } from "@/lib/team/direct/appDirectConversations";
import { rememberedServers, rememberServer, useDirectMemory } from "@/lib/team/direct/directMemory";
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
	mocks.invoke.mockImplementation(async (command: string, args?: { server?: { profile: string } }) => {
		if (command === "dure_backend_profiles") {
			if (!catalog) throw new Error("not read");
			return { schemaVersion: 1, profiles: catalog };
		}
		if (command === "hub_personal" || command === "hub_server_personal") {
			asked.push(args?.server?.profile ?? "local");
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

	it("asks nothing once no screen shows it", async () => {
		const hook = shown();
		await vi.waitFor(() => expect(asked).toEqual(["local"]));
		hook.unmount();
		mocks.invoke.mockClear();
		await act(async () => useStore.setState({ sshHosts: [] }));
		expect(mocks.invoke).not.toHaveBeenCalled();
	});
});

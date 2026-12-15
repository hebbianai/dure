import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { RemotePortForwardV1 } from "@/lib/ssh/remotePorts";
import type { SshHostConfig } from "@/types";

const mocks = vi.hoisted(() => ({
	open: new Map<string, number[]>(),
	listening: new Map<string, { port: number; forwardAddress: string }[]>(),
	beforeOpen: { run: (_port: number) => {} },
	whileReading: { run: () => {} },
	whileListing: { run: () => {} },
	failClose: { now: false },
}));
vi.mock("@/lib/ipc/remotePorts", () => ({
	remotePortsSupported: async () => true,
	listRemotePorts: vi.fn(async (target: { hostId: string }) => {
		mocks.whileListing.run();
		return {
			schemaVersion: 1,
			hostId: target.hostId,
			ports: (mocks.listening.get(target.hostId) ?? []).map((port) => ({
				...port,
				addresses: [port.forwardAddress],
			})),
		};
	}),
	remotePortForwards: async (hostId: string) => {
		mocks.whileReading.run();
		return (mocks.open.get(hostId) ?? []).map((remotePort) =>
			forwardOf(hostId, remotePort),
		);
	},
	openRemotePortForward: vi.fn(
		async (
			target: { hostId: string },
			port: { port: number; forwardAddress: string },
		) => {
			if (port.forwardAddress === "localhost") {
				throw "remote_port_forward_invalid: the address on the Host is not an IP address";
			}
			mocks.beforeOpen.run(port.port);
			const open = mocks.open.get(target.hostId) ?? [];
			if (!open.includes(port.port)) open.push(port.port);
			mocks.open.set(target.hostId, open);
			return forwardOf(target.hostId, port.port, port.forwardAddress);
		},
	),
	closeRemotePortForward: vi.fn(async (hostId: string, remotePort: number) => {
		if (mocks.failClose.now) throw new Error("remote_port_forward_task_failed");
		mocks.open.set(
			hostId,
			(mocks.open.get(hostId) ?? []).filter((port) => port !== remotePort),
		);
	}),
	closeRemotePortForwardsOf: vi.fn(async (hostId: string) => {
		mocks.open.delete(hostId);
	}),
}));
vi.mock("@/lib/ipc/sessions", async (original) => ({
	...(await original<typeof import("@/lib/ipc/sessions")>()),
	prepareTrustedSshTarget: async (
		hosts: readonly SshHostConfig[],
		hostId: string,
	) => {
		if (!hosts.some((host) => host.id === hostId)) {
			throw new Error("trusted_ssh_host_not_registered");
		}
		return { schemaVersion: 1, hostId };
	},
}));

import {
	closeRemotePortForwardsOf,
	listRemotePorts,
	openRemotePortForward,
} from "@/lib/ipc/remotePorts";
import { useStore } from "@/store";
import {
	forwardHostPage,
	forwardRemotePort,
	hostsLosingForwards,
	reopenSavedPortForwards,
	startRemotePortForwardLifecycle,
	startSavedPortForwardReopening,
	stopRemotePortForward,
} from "./remotePortForwardLifecycle";

function forwardOf(
	hostId: string,
	remotePort: number,
	remoteAddress = "127.0.0.1",
): RemotePortForwardV1 {
	return { hostId, remotePort, remoteAddress, localPort: remotePort };
}

const dev: SshHostConfig = {
	id: "dev",
	name: "dev",
	host: "192.0.2.10",
	port: 22,
	user: "me",
	auth: "key",
	keyPath: "~/.ssh/id_ed25519",
};
const build: SshHostConfig = { ...dev, id: "build", name: "build" };
const web = { remotePort: 3000, remoteAddress: "127.0.0.1" };
const api = { remotePort: 8000, remoteAddress: "::1" };
const kept = (
	host: SshHostConfig,
	...ports: (typeof web)[]
): Record<string, { hostId: string } & typeof web> =>
	Object.fromEntries(
		ports.map((port) => [`${host.id}:${port.remotePort}`, { hostId: host.id, ...port }]),
	);
const keptPorts = (hostId: string) =>
	Object.values(useStore.getState().savedPortForwards)
		.filter((forward) => forward.hostId === hostId)
		.map((forward) => forward.remotePort)
		.sort();

afterEach(() => {
	vi.clearAllMocks();
	vi.restoreAllMocks();
	mocks.open.clear();
	mocks.listening.clear();
	mocks.beforeOpen.run = () => {};
	mocks.whileReading.run = () => {};
	mocks.whileListing.run = () => {};
	mocks.failClose.now = false;
	useStore.setState({ sshHosts: [], savedPortForwards: {} });
});

describe("which Hosts lose their forwards", () => {
	it("keeps them through a rename and a new Host beside them", () => {
		expect(
			hostsLosingForwards([dev], [{ ...dev, name: "renamed" }, build]),
		).toEqual([]);
	});

	it("closes them when the Host is removed or leads elsewhere", () => {
		expect(hostsLosingForwards([dev, build], [build])).toEqual(["dev"]);
		for (const moved of [
			{ ...dev, host: "192.0.2.11" },
			{ ...dev, port: 2222 },
			{ ...dev, user: "root" },
			{ ...dev, keyPath: "~/.ssh/other" },
			{ ...dev, sshConfigAlias: "dev-via-bastion" },
		]) {
			expect(hostsLosingForwards([dev], [moved])).toEqual(["dev"]);
		}
	});
});

describe("the forwards lifecycle", () => {
	it("closes and forgets the forwards of a Host the list loses, whoever changed it", () => {
		useStore.setState({
			sshHosts: [dev, build],
			savedPortForwards: { ...kept(dev, web), ...kept(build, web) },
		});
		const stop = startRemotePortForwardLifecycle();
		useStore.setState({ sshHosts: [{ ...dev, name: "renamed" }] });
		expect(vi.mocked(closeRemotePortForwardsOf).mock.calls).toEqual([
			["build"],
		]);
		expect(useStore.getState().savedPortForwards).toEqual(kept(dev, web));
		stop();
		useStore.setState({ sshHosts: [] });
		expect(closeRemotePortForwardsOf).toHaveBeenCalledTimes(1);
	});
});

describe("forwarding a Host's port", () => {
	beforeEach(() => useStore.setState({ sshHosts: [dev, build] }));

	it("keeps a forward until it is stopped", async () => {
		await expect(forwardRemotePort("dev", api)).resolves.toEqual(
			forwardOf("dev", 8000, "::1"),
		);
		await forwardRemotePort("dev", web);
		expect(useStore.getState().savedPortForwards).toEqual(kept(dev, api, web));
		await stopRemotePortForward("dev", 8000);
		expect(useStore.getState().savedPortForwards).toEqual(kept(dev, web));
		expect(mocks.open.get("dev")).toEqual([3000]);
	});

	it("forgets a forward before stopping it, even when the stop fails", async () => {
		await forwardRemotePort("dev", web);
		mocks.failClose.now = true;
		await expect(stopRemotePortForward("dev", 3000)).rejects.toThrow(
			"remote_port_forward_task_failed",
		);
		expect(useStore.getState().savedPortForwards).toEqual({});
	});

	it("closes and does not keep a forward whose Host moved while it opened", async () => {
		mocks.open.set("dev", [8000]);
		mocks.beforeOpen.run = () =>
			useStore.setState({ sshHosts: [{ ...dev, host: "192.0.2.11" }, build] });
		await expect(forwardRemotePort("dev", web)).rejects.toThrow(
			"remote_port_forward_host_changed",
		);
		// Only the forward it opened closes.
		expect(mocks.open.get("dev")).toEqual([8000]);
		expect(useStore.getState().savedPortForwards).toEqual({});
	});

	it("keeps nothing for a Host that is not registered", async () => {
		await expect(forwardRemotePort("gone", web)).rejects.toThrow(
			"trusted_ssh_host_not_registered",
		);
		expect(openRemotePortForward).not.toHaveBeenCalled();
		expect(useStore.getState().savedPortForwards).toEqual({});
	});
});

describe("opening a page the Host's terminal names", () => {
	beforeEach(() => useStore.setState({ sshHosts: [dev] }));

	it("forwards the port the Host user's own process listens on, keeps it, and opens the page there", async () => {
		mocks.listening.set("dev", [{ port: 5173, forwardAddress: "::1" }]);
		await expect(
			forwardHostPage("dev", "http://0.0.0.0:5173/app?q=1"),
		).resolves.toEqual({ page: "http://localhost:5173/app?q=1" });
		expect(openRemotePortForward).toHaveBeenCalledWith(
			{ schemaVersion: 1, hostId: "dev" },
			{ port: 5173, forwardAddress: "::1" },
		);
		expect(useStore.getState().savedPortForwards).toEqual(
			kept(dev, { remotePort: 5173, remoteAddress: "::1" }),
		);
	});

	it("opens through the forward already open, without asking the Host", async () => {
		mocks.open.set("dev", [3000]);
		await expect(forwardHostPage("dev", "http://localhost:3000/")).resolves.toEqual({
			page: "http://localhost:3000/",
		});
		expect(listRemotePorts).not.toHaveBeenCalled();
		expect(openRemotePortForward).not.toHaveBeenCalled();
	});

	it("forwards nothing when the Host moved while its ports were read", async () => {
		mocks.listening.set("dev", [{ port: 5173, forwardAddress: "::1" }]);
		mocks.whileListing.run = () =>
			useStore.setState({ sshHosts: [{ ...dev, host: "192.0.2.99" }] });
		await expect(forwardHostPage("dev", "http://localhost:5173/")).rejects.toThrow(
			"remote_port_forward_host_changed",
		);
		expect(openRemotePortForward).not.toHaveBeenCalled();
		expect(useStore.getState().savedPortForwards).toEqual({});
	});

	it("forwards no port that nothing of the Host user's listens on", async () => {
		mocks.listening.set("dev", [{ port: 8000, forwardAddress: "127.0.0.1" }]);
		await expect(forwardHostPage("dev", "http://127.0.0.1:5432/")).resolves.toEqual({
			notListening: 5432,
		});
		expect(openRemotePortForward).not.toHaveBeenCalled();
		expect(useStore.getState().savedPortForwards).toEqual({});
	});
});

describe("reopening kept forwards", () => {
	beforeEach(() =>
		useStore.setState({
			sshHosts: [dev, build],
			savedPortForwards: { ...kept(dev, web, api), ...kept(build, api) },
		}),
	);

	it("opens only the Host's kept forwards that are not open", async () => {
		mocks.open.set("dev", [3000]);
		await reopenSavedPortForwards("dev");
		expect(vi.mocked(openRemotePortForward).mock.calls).toEqual([
			[{ schemaVersion: 1, hostId: "dev" }, { port: 8000, forwardAddress: "::1" }],
		]);
		await reopenSavedPortForwards("dev");
		expect(openRemotePortForward).toHaveBeenCalledTimes(1);
	});

	it("opens nothing for a Host that moved while the open forwards were read", async () => {
		mocks.whileReading.run = () =>
			useStore.setState({ sshHosts: [{ ...dev, user: "root" }, build] });
		await reopenSavedPortForwards("dev");
		expect(openRemotePortForward).not.toHaveBeenCalled();
	});

	it("closes a forward stopped while it reopened", async () => {
		mocks.beforeOpen.run = (port) => {
			if (port === 3000) useStore.getState().forgetPortForward("dev", 3000);
		};
		await reopenSavedPortForwards("dev");
		expect(mocks.open.get("dev")).toEqual([8000]);
		expect(keptPorts("dev")).toEqual([8000]);
	});

	it("opens the rest when one fails, and forgets one the app refuses as malformed", async () => {
		useStore.setState({
			savedPortForwards: {
				...kept(dev, web, api),
				...kept(dev, { remotePort: 5000, remoteAddress: "localhost" }),
			},
		});
		await expect(reopenSavedPortForwards("dev")).rejects.toThrow(
			"5000: remote_port_forward_invalid",
		);
		expect(mocks.open.get("dev")).toEqual([3000, 8000]);
		expect(keptPorts("dev")).toEqual([3000, 8000]);
	});

	it("reopens every Host's once the saved state has loaded, and once only", async () => {
		let loaded = false;
		let finish = () => {};
		vi.spyOn(useStore.persist, "hasHydrated").mockImplementation(() => loaded);
		vi.spyOn(useStore.persist, "onFinishHydration").mockImplementation(
			(listener) => {
				finish = () => listener(useStore.getState());
				return () => {};
			},
		);
		startSavedPortForwardReopening();
		await Promise.resolve();
		expect(openRemotePortForward).not.toHaveBeenCalled();
		loaded = true;
		finish();
		await vi.waitFor(() => {
			expect(mocks.open.get("dev")).toEqual([3000, 8000]);
			expect(mocks.open.get("build")).toEqual([8000]);
		});
		// A later load, as when another window writes, reopens nothing, even
		// with the forwards gone meanwhile.
		mocks.open.clear();
		finish();
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(mocks.open.size).toBe(0);
		expect(openRemotePortForward).toHaveBeenCalledTimes(3);
	});
});

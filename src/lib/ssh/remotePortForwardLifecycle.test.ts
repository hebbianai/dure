import { afterEach, describe, expect, it, vi } from "vitest";
import type { SshHostConfig } from "@/types";

const mocks = vi.hoisted(() => ({ close: vi.fn(async () => {}) }));
vi.mock("@/lib/ipc/remotePorts", () => ({
	closeRemotePortForwardsOf: mocks.close,
}));

import { useStore } from "@/store";
import {
	hostsLosingForwards,
	startRemotePortForwardLifecycle,
} from "./remotePortForwardLifecycle";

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
	afterEach(() => {
		mocks.close.mockClear();
		useStore.setState({ sshHosts: [] });
	});

	it("closes the forwards of a Host the list loses, whoever changed it", () => {
		useStore.setState({ sshHosts: [dev, build] });
		const stop = startRemotePortForwardLifecycle();
		useStore.setState({ sshHosts: [{ ...dev, name: "renamed" }] });
		expect(mocks.close.mock.calls).toEqual([["build"]]);
		stop();
		useStore.setState({ sshHosts: [] });
		expect(mocks.close).toHaveBeenCalledTimes(1);
	});
});

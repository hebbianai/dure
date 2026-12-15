// @vitest-environment jsdom
import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
	RemoteListeningPortV1,
	RemotePortForwardV1,
} from "@/lib/ssh/remotePorts";
import type { SshHostConfig } from "@/types";

const mocks = vi.hoisted(() => ({
	listRemotePorts: vi.fn(),
	remotePortForwards: vi.fn(),
	openRemotePortForward: vi.fn(),
	closeRemotePortForward: vi.fn(),
	prepareTrustedSshTarget: vi.fn(),
	openExternalUrl: vi.fn(),
}));

vi.mock("@/lib/ipc/remotePorts", () => ({
	listRemotePorts: mocks.listRemotePorts,
	remotePortForwards: mocks.remotePortForwards,
	openRemotePortForward: mocks.openRemotePortForward,
	closeRemotePortForward: mocks.closeRemotePortForward,
	remotePortsSupported: async () => true,
}));
vi.mock("@/lib/ipc/sessions", () => ({
	prepareTrustedSshTarget: mocks.prepareTrustedSshTarget,
}));
vi.mock("@/lib/platform/externalOpen", () => ({
	openExternalUrl: mocks.openExternalUrl,
}));
vi.mock("@/lib/i18n", () => ({
	t: (key: string, params?: Record<string, unknown>) =>
		params ? `${key} ${JSON.stringify(params)}` : key,
}));

import { useStore } from "@/store";
import { RemotePortsDialog } from "./RemotePortsDialog";

const host: SshHostConfig = {
	id: "dev",
	name: "dev box",
	host: "192.0.2.10",
	port: 22,
	user: "me",
	auth: "auto",
};
const target = { schemaVersion: 1, hostId: "dev" };
const python: RemoteListeningPortV1 = {
	port: 8000,
	addresses: ["0.0.0.0"],
	forwardAddress: "127.0.0.1",
	process: { pid: 812, name: "python3" },
};
const vite: RemoteListeningPortV1 = {
	port: 5173,
	addresses: ["::1"],
	forwardAddress: "::1",
	process: { pid: 900, name: "node" },
};
const forward = (
	remotePort: number,
	localPort: number,
	extra: Partial<RemotePortForwardV1> = {},
): RemotePortForwardV1 => ({
	hostId: "dev",
	remotePort,
	remoteAddress: "127.0.0.1",
	localPort,
	...extra,
});

const row = (port: number) => {
	const found = document.querySelector<HTMLElement>(
		`[data-remote-port="${port}"]`,
	);
	if (!found) throw new Error(`no row for port ${port}`);
	return within(found);
};

describe("a Host's Ports", () => {
	beforeEach(() => {
		mocks.prepareTrustedSshTarget.mockResolvedValue(target);
		mocks.listRemotePorts.mockResolvedValue({
			schemaVersion: 1,
			hostId: "dev",
			ports: [python, vite],
		});
		mocks.remotePortForwards.mockResolvedValue([]);
		useStore.setState({ sshHosts: [host], savedPortForwards: {} });
	});

	afterEach(() => {
		cleanup();
		vi.clearAllMocks();
		useStore.setState({ sshHosts: [], savedPortForwards: {} });
	});

	it("lists the Host's ports by number with what holds them", async () => {
		render(<RemotePortsDialog host={host} onClose={() => {}} />);
		await waitFor(() => row(5173));
		const ports = Array.from(
			document.querySelectorAll("[data-remote-port]"),
			(element) => element.getAttribute("data-remote-port"),
		);
		expect(ports).toEqual(["5173", "8000"]);
		expect(row(8000).getByText("python3")).toBeTruthy();
		expect(mocks.listRemotePorts).toHaveBeenCalledWith(target);
	});

	it("forwards a port to where the listing says, then offers its local address", async () => {
		mocks.openRemotePortForward.mockImplementation(async () => {
			mocks.remotePortForwards.mockResolvedValue([forward(5173, 5174)]);
			return forward(5173, 5174);
		});
		render(<RemotePortsDialog host={host} onClose={() => {}} />);
		await waitFor(() => row(5173));
		fireEvent.click(
			row(5173).getByRole("button", { name: /ssh\.ports\.forwardPort/ }),
		);
		await waitFor(() => row(5173).getByText("localhost:5174"));
		expect(mocks.openRemotePortForward).toHaveBeenCalledWith(target, {
			port: 5173,
			forwardAddress: "::1",
		});
		// 5173 was taken here, so the forward says where it landed.
		const opened = row(5173).getByRole("button", { name: "localhost:5174" });
		expect(opened.textContent).toBe("→localhost:5174");
		fireEvent.click(row(5173).getByText("localhost:5174"));
		expect(mocks.openExternalUrl).toHaveBeenCalledWith(
			"http://localhost:5174/",
		);
		expect(Object.values(useStore.getState().savedPortForwards)).toEqual([
			{ hostId: "dev", remotePort: 5173, remoteAddress: "127.0.0.1" },
		]);
	});

	it("opens the Host's kept forwards that are not open", async () => {
		useStore.setState({
			savedPortForwards: {
				"dev:8000": { hostId: "dev", remotePort: 8000, remoteAddress: "127.0.0.1" },
			},
		});
		mocks.openRemotePortForward.mockImplementation(async () => {
			mocks.remotePortForwards.mockResolvedValue([forward(8000, 8000)]);
			return forward(8000, 8000);
		});
		render(<RemotePortsDialog host={host} onClose={() => {}} />);
		await waitFor(() => row(8000).getByText("localhost:8000"));
		expect(mocks.openRemotePortForward).toHaveBeenCalledWith(target, {
			port: 8000,
			forwardAddress: "127.0.0.1",
		});
	});

	it("stops a forward, and forgets it", async () => {
		useStore.setState({
			savedPortForwards: {
				"dev:8000": { hostId: "dev", remotePort: 8000, remoteAddress: "127.0.0.1" },
			},
		});
		mocks.remotePortForwards.mockResolvedValue([forward(8000, 8000)]);
		mocks.closeRemotePortForward.mockImplementation(async () => {
			mocks.remotePortForwards.mockResolvedValue([]);
		});
		render(<RemotePortsDialog host={host} onClose={() => {}} />);
		await waitFor(() => row(8000).getByText("localhost:8000"));
		expect(
			row(8000).getByRole("button", { name: "localhost:8000" }).textContent,
		).toBe("localhost:8000");
		fireEvent.click(
			row(8000).getByRole("button", { name: /ssh\.ports\.stopPort/ }),
		);
		await waitFor(() =>
			row(8000).getByRole("button", { name: /ssh\.ports\.forwardPort/ }),
		);
		expect(mocks.closeRemotePortForward).toHaveBeenCalledWith("dev", 8000);
		expect(useStore.getState().savedPortForwards).toEqual({});
	});

	it("says why a forward's last connection failed, at its row", async () => {
		mocks.remotePortForwards.mockResolvedValue([
			forward(8000, 8000, {
				failure: {
					code: "hmux_ssh_forward_unanswered",
					message: "nothing on the Host answers at 127.0.0.1:8000",
				},
			}),
		]);
		render(<RemotePortsDialog host={host} onClose={() => {}} />);
		await waitFor(() => row(8000).getByText(/ssh\.ports\.failure\.unanswered/));
	});

	it("keeps a forward whose server stopped, and says it stopped", async () => {
		mocks.listRemotePorts.mockResolvedValue({
			schemaVersion: 1,
			hostId: "dev",
			ports: [python],
		});
		mocks.remotePortForwards.mockResolvedValue([forward(3000, 3000)]);
		render(<RemotePortsDialog host={host} onClose={() => {}} />);
		await waitFor(() => row(3000).getByText("ssh.ports.notListening"));
		expect(row(3000).getByText("localhost:3000")).toBeTruthy();
		// The state wraps where a process name is cut short.
		expect(row(3000).getByText("ssh.ports.notListening").className).not.toMatch(
			/\btruncate\b/,
		);
		expect(row(8000).getByText("python3").className).toMatch(/\btruncate\b/);
	});

	it("says so when nothing listens, and when the ports can't be read", async () => {
		mocks.listRemotePorts.mockResolvedValueOnce({
			schemaVersion: 1,
			hostId: "dev",
			ports: [],
		});
		render(<RemotePortsDialog host={host} onClose={() => {}} />);
		await waitFor(() => screen.getByText("ssh.ports.empty"));

		mocks.listRemotePorts.mockRejectedValueOnce(
			new Error("hmux_ssh_ports_unlisted: no lsof"),
		);
		fireEvent.click(screen.getByRole("button", { name: "common.refresh" }));
		await waitFor(() => screen.getByText(/ssh\.ports\.listFailed/));
		expect(screen.queryByText("ssh.ports.empty")).toBeNull();
	});
});

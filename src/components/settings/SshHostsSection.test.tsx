// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { SshHostRemovalPlan } from "@/lib/agents/sshHostRemovalPlan";
import type { SshHostConfig } from "@/types";

const mocks = vi.hoisted(() => ({
	messageDialog: vi.fn(),
	forgetKeptOfServer: vi.fn(),
	openTerminalPanel: vi.fn(),
	remotePortsSupported: vi.fn(async () => false),
	addSshHostDialog: vi.fn(),
	addRemoteProjectDialog: vi.fn(),
	remotePortsDialog: vi.fn(),
	readSshHostRemovalPlan: vi.fn(),
	executeSshHostRemoval: vi.fn(),
	forgetSshHostBackendProfile: vi.fn(),
	sshHostHasBackendProfile: vi.fn(),
	messagesStoppedWithHost: vi.fn(),
	askBackendRemoval: vi.fn(),
	openSettingsPage: vi.fn(),
	updateHostTools: vi.fn(),
	acceptedKeys: new Map<string, import("@/lib/ipc").SshAcceptedKey[]>(),
	keyAsks: [] as import("@/lib/ipc").SshKeyAsk[],
}));

vi.mock("@/lib/ipc/dureBackendProfiles", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureBackendProfiles")>()),
	listDureBackendProfilesIfAny: async () => [],
}));
vi.mock("@/lib/ipc/keptValues", () => ({ forgetKeptOfServer: mocks.forgetKeptOfServer }));
vi.mock("@tauri-apps/plugin-dialog", () => ({
	message: mocks.messageDialog,
}));
vi.mock("@/lib/workspace/dock/terminalOpen", () => ({
	openTerminalPanel: mocks.openTerminalPanel,
}));
vi.mock("@/lib/ipc/remotePorts", async (original) => ({
	...(await original<typeof import("@/lib/ipc/remotePorts")>()),
	remotePortsSupported: mocks.remotePortsSupported,
	remotePortForwards: async () => [],
}));
vi.mock("@/components/ssh/SshHostDialogs", () => ({
	AddSshHostDialog: (props: {
		existing?: SshHostConfig;
		onClose: () => void;
	}) => {
		mocks.addSshHostDialog(props);
		return (
			<div data-testid="add-ssh-host-dialog">
				{props.existing ? `edit:${props.existing.id}` : "add"}
				<button type="button" onClick={props.onClose}>
					close-host-dialog
				</button>
			</div>
		);
	},
	AddRemoteProjectDialog: (props: {
		hostId: string;
		onClose: () => void;
		onLeave?: () => void;
	}) => {
		mocks.addRemoteProjectDialog(props);
		return (
			<div data-testid="add-remote-project-dialog">
				project:{props.hostId}
				<button type="button" onClick={props.onClose}>
					close-project-dialog
				</button>
				<button type="button" onClick={() => props.onLeave?.()}>
					leave-project-dialog
				</button>
			</div>
		);
	},
}));
vi.mock("@/components/ssh/RemotePortsDialog", () => ({
	RemotePortsDialog: (props: { host: SshHostConfig; onClose: () => void }) => {
		mocks.remotePortsDialog(props);
		return (
			<div data-testid="remote-ports-dialog">
				ports:{props.host.id}
				<button type="button" onClick={props.onClose}>
					close-ports-dialog
				</button>
			</div>
		);
	},
}));
vi.mock("@/lib/agents/sshHostRemovalPlan", async (original) => ({
	...(await original<typeof import("@/lib/agents/sshHostRemovalPlan")>()),
	readSshHostRemovalPlan: mocks.readSshHostRemovalPlan,
	forgetSshHostBackendProfile: mocks.forgetSshHostBackendProfile,
	sshHostHasBackendProfile: mocks.sshHostHasBackendProfile,
	messagesStoppedWithHost: mocks.messagesStoppedWithHost,
}));
vi.mock("@/lib/agents/resourceLifecycle", async (original) => ({
	...(await original<typeof import("@/lib/agents/resourceLifecycle")>()),
	executeSshHostRemoval: mocks.executeSshHostRemoval,
}));
vi.mock("@/lib/platform/backendActions", async (original) => ({
	...(await original<typeof import("@/lib/platform/backendActions")>()),
	askBackendRemoval: mocks.askBackendRemoval,
}));
vi.mock("@/lib/settings/settingsBus", async (original) => ({
	...(await original<typeof import("@/lib/settings/settingsBus")>()),
	openSettingsPage: mocks.openSettingsPage,
}));
vi.mock("@/lib/ssh/hostTools", async (original) => ({
	...(await original<typeof import("@/lib/ssh/hostTools")>()),
	updateHostTools: mocks.updateHostTools,
}));
vi.mock("@/lib/ssh/dureAcceptedKeys", () => ({
	useDureAcceptedKeys: () => mocks.acceptedKeys,
}));
vi.mock("@/lib/ssh/sshKeyAsks", async (original) => ({
	...(await original<typeof import("@/lib/ssh/sshKeyAsks")>()),
	useSshKeyAsks: () => mocks.keyAsks,
}));

import { SshHostsSection } from "@/components/settings/SshHostsSection";
import { SshHostUnreachedError } from "@/lib/agents/sshHostUnreached";
import { currentLang, setLang, t } from "@/lib/i18n";
import { noteHostTools } from "@/lib/ssh/hostTools";
import { useStore } from "@/store";

const PROD_HOST: SshHostConfig = {
	id: "host-prod",
	registrationGeneration: "gen-1",
	name: "prod",
	host: "prod.example.com",
	port: 2222,
	user: "ubuntu",
	auth: "auto",
};

const REMOVAL_PLAN: SshHostRemovalPlan = {
	hostId: "host-prod",
	scope: {
		hostId: PROD_HOST.id,
		host: PROD_HOST,
		projects: [],
		agents: [],
	},
	projectIds: ["proj-1"],
	agents: [],
	panes: [],
};

describe("SshHostsSection", () => {
	const previousLang = currentLang();
	let previousState: ReturnType<typeof useStore.getState>;

	beforeEach(() => {
		setLang("en");
		vi.clearAllMocks();
		mocks.acceptedKeys = new Map();
		mocks.keyAsks = [];
		mocks.remotePortsSupported.mockResolvedValue(false);
		mocks.readSshHostRemovalPlan.mockResolvedValue(REMOVAL_PLAN);
		mocks.executeSshHostRemoval.mockResolvedValue(undefined);
		mocks.forgetKeptOfServer.mockResolvedValue({ taken: true, left: 0 });
		mocks.forgetSshHostBackendProfile.mockResolvedValue(null);
		mocks.sshHostHasBackendProfile.mockResolvedValue(false);
		mocks.messagesStoppedWithHost.mockResolvedValue(undefined);
		previousState = useStore.getState();
		useStore.setState({
			sshHosts: [],
			activeDesktopId: "desk-main",
		});
	});

	afterEach(() => {
		cleanup();
		useStore.setState(previousState);
		setLang(previousLang);
	});

	it("renders empty state and opens AddSshHostDialog from the Add button", () => {
		render(<SshHostsSection onClose={vi.fn()} />);

		expect(screen.getByRole("status").textContent).toBe(t("ssh.hosts.empty"));
		expect(screen.getByText(t("ssh.hosts.emptyDescription"))).toBeTruthy();

		fireEvent.click(screen.getByRole("button", { name: t("common.addSshHost") }));
		expect(screen.getByTestId("add-ssh-host-dialog").textContent).toContain("add");

		fireEvent.click(screen.getByRole("button", { name: "close-host-dialog" }));
		expect(screen.queryByTestId("add-ssh-host-dialog")).toBeNull();
	});

	it("shows host address, key mark, opens SSH terminal and closes Settings", () => {
		mocks.acceptedKeys = new Map([
			[
				PROD_HOST.id,
				[
					{
						hostId: PROD_HOST.id,
						name: "prod.example.com",
						keyType: "ssh-ed25519",
						fingerprint: "SHA256:abc",
						via: "dure",
						at: "2026-01-01T00:00:00Z",
						pinnedByProfiles: [],
					},
				],
			],
		]);
		useStore.setState({ sshHosts: [PROD_HOST], activeDesktopId: "desk-42" });
		const onClose = vi.fn();

		render(<SshHostsSection onClose={onClose} />);

		expect(screen.getByText("prod")).toBeTruthy();
		expect(screen.getByText("ubuntu@prod.example.com:2222")).toBeTruthy();
		expect(
			document.querySelector('[data-slot="ssh-key-mark"][data-key-state="accepted"]'),
		).not.toBeNull();

		fireEvent.click(
			screen.getByRole("button", {
				name: `${t("ssh.hosts.openTerminal")}: prod`,
			}),
		);

		expect(mocks.openTerminalPanel).toHaveBeenCalledWith("desk-42", {
			kind: "ssh",
			hostId: "host-prod",
			hostName: "prod",
		});
		expect(onClose).toHaveBeenCalledOnce();
	});

	it("opens edit, remote ports (only when supported), and remote project dialogs", async () => {
		mocks.remotePortsSupported.mockResolvedValue(true);
		useStore.setState({ sshHosts: [PROD_HOST] });
		const onClose = vi.fn();

		render(<SshHostsSection onClose={onClose} />);

		const portsButton = await screen.findByRole("button", {
			name: `${t("ssh.ports.menu")}: prod`,
		});
		fireEvent.click(portsButton);
		expect(screen.getByTestId("remote-ports-dialog").textContent).toContain(
			"ports:host-prod",
		);
		fireEvent.click(screen.getByRole("button", { name: "close-ports-dialog" }));

		fireEvent.click(
			screen.getByRole("button", { name: `${t("ssh.hosts.edit")}: prod` }),
		);
		expect(screen.getByTestId("add-ssh-host-dialog").textContent).toContain(
			"edit:host-prod",
		);
		fireEvent.click(screen.getByRole("button", { name: "close-host-dialog" }));

		fireEvent.click(
			screen.getByRole("button", {
				name: `${t("ssh.remoteExplorer.addProject")}: prod`,
			}),
		);
		expect(
			screen.getByTestId("add-remote-project-dialog").textContent,
		).toContain("project:host-prod");

		fireEvent.click(
			screen.getByRole("button", { name: "leave-project-dialog" }),
		);
		expect(screen.queryByTestId("add-remote-project-dialog")).toBeNull();
		expect(onClose).toHaveBeenCalledOnce();
	});

	it("says under its host that the tools' download failed, and tries again", async () => {
		mocks.updateHostTools.mockResolvedValue(undefined);
		useStore.setState({ sshHosts: [PROD_HOST] });
		const said = { host: PROD_HOST.host, port: 2222, user: "ubuntu", received: 0, total: null };
		render(<SshHostsSection onClose={vi.fn()} />);
		const retry = () => screen.queryByRole("button", { name: t("common.retry") });

		act(() => noteHostTools({ ...said, done: false, error: null }));
		expect(document.querySelector("[data-ssh-host]")?.textContent).toContain(t("ssh.hostTools.downloading"));
		expect(retry()).toBeNull();

		act(() => noteHostTools({ ...said, done: false, error: "host_tools_unreachable: timed out" }));
		expect(screen.getByRole("status").textContent).toContain(t("ssh.hostTools.unreachable"));
		fireEvent.click(retry()!);
		await waitFor(() => expect(mocks.updateHostTools).toHaveBeenCalledWith([PROD_HOST], PROD_HOST));

		// Another failure takes the sentence's place, without codes or numbers.
		const row = () => screen.getByRole("status").textContent;
		const code = "remote_git_checkout_capability_unavailable: ";
		const tryAgain = async (failure: string) => {
			mocks.updateHostTools.mockRejectedValueOnce(new Error(code + failure));
			await waitFor(() => expect(retry()).toHaveProperty("disabled", false));
			fireEvent.click(retry()!);
		};
		await tryAgain("could not reach 10.0.0.1:2222 over SSH: Connection refused (os error 111)");
		await waitFor(() =>
			expect(row()).toBe(
				t("ssh.hostTools.hostUnreachable", { host: PROD_HOST.name, reason: "Connection refused" }),
			),
		);
		await tryAgain("No space left on device (os error 28)");
		await waitFor(() =>
			expect(row()).toBe(
				t("ssh.hostTools.notSetUp", { host: PROD_HOST.name, reason: "No space left on device" }),
			),
		);

		act(() => noteHostTools({ ...said, done: true, error: null }));
		expect(retry()).toBeNull();
	});

	it("hides port forwarding action when remote ports are unsupported", async () => {
		mocks.remotePortsSupported.mockResolvedValue(false);
		useStore.setState({ sshHosts: [PROD_HOST] });

		render(<SshHostsSection onClose={vi.fn()} />);

		await waitFor(() =>
			expect(mocks.remotePortsSupported).toHaveBeenCalled(),
		);
		expect(
			screen.queryByRole("button", { name: `${t("ssh.ports.menu")}: prod` }),
		).toBeNull();
	});

	it("runs the safe inline removal flow including backend-first action", async () => {
		mocks.sshHostHasBackendProfile.mockResolvedValue(true);
		mocks.messagesStoppedWithHost.mockResolvedValue(["staging"]);
		useStore.setState({ sshHosts: [PROD_HOST] });

		render(<SshHostsSection onClose={vi.fn()} />);

		fireEvent.click(
			screen.getByRole("button", {
				name: `${t("ssh.removeHost.action")}: prod`,
			}),
		);

		const removeConfirm = await screen.findByRole("button", {
			name: t("ssh.removeHost.confirmLabel"),
		});
		const backendFirst = await screen.findByRole("button", {
			name: t("ssh.removeHost.backendFirst"),
		});
		const dialogLabel = screen.getByRole("alertdialog").getAttribute("aria-label");
		expect(dialogLabel).toContain(t("ssh.removeHost.keepsBackend"));
		expect(dialogLabel).toContain(t("ssh.removeHost.forgetKept"));
		expect(dialogLabel).toContain("staging");

		fireEvent.click(backendFirst);
		expect(mocks.askBackendRemoval).toHaveBeenCalledWith("host-prod");
		expect(mocks.openSettingsPage).toHaveBeenCalledWith("backends");
		expect(mocks.executeSshHostRemoval).not.toHaveBeenCalled();

		// Arm again and confirm removal.
		fireEvent.click(
			screen.getByRole("button", {
				name: `${t("ssh.removeHost.action")}: prod`,
			}),
		);
		fireEvent.click(
			await screen.findByRole("button", {
				name: t("ssh.removeHost.confirmLabel"),
			}),
		);
		await waitFor(() =>
			expect(mocks.executeSshHostRemoval).toHaveBeenCalledWith(REMOVAL_PLAN, {
				fromAppOnly: false,
			}),
		);
		await waitFor(() => expect(mocks.forgetSshHostBackendProfile).toHaveBeenCalledWith(REMOVAL_PLAN));
		expect(mocks.forgetKeptOfServer).toHaveBeenCalledExactlyOnceWith(PROD_HOST);
		expect(mocks.forgetKeptOfServer).toHaveBeenCalledBefore(mocks.forgetSshHostBackendProfile);
		expect(removeConfirm).toBeTruthy();
	});

	it("offers app-only removal via SshHostUnreachedDialog when the server is unreachable", async () => {
		mocks.executeSshHostRemoval
			.mockRejectedValueOnce(new SshHostUnreachedError("unreachable"))
			.mockResolvedValueOnce(undefined);
		useStore.setState({ sshHosts: [PROD_HOST] });

		render(<SshHostsSection onClose={vi.fn()} />);

		fireEvent.click(
			screen.getByRole("button", {
				name: `${t("ssh.removeHost.action")}: prod`,
			}),
		);
		fireEvent.click(
			await screen.findByRole("button", {
				name: t("ssh.removeHost.confirmLabel"),
			}),
		);

		const fromAppOnly = await screen.findByRole("button", {
			name: t("ssh.removeHost.fromAppOnly"),
		});
		expect(mocks.forgetKeptOfServer).not.toHaveBeenCalled();
		fireEvent.click(fromAppOnly);
		await waitFor(() => expect(mocks.forgetKeptOfServer).toHaveBeenCalledExactlyOnceWith(PROD_HOST));

		await waitFor(() =>
			expect(mocks.executeSshHostRemoval).toHaveBeenLastCalledWith(
				REMOVAL_PLAN,
				{ fromAppOnly: true },
			),
		);
		expect(mocks.messageDialog).not.toHaveBeenCalled();
	});
});

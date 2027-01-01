// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	renderHook,
	screen,
	within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as system from "@/lib/ipc/system";
import * as hostPhones from "@/lib/ipc/hostPhones";
import { useServerPhones } from "./useServerPhones";
import { setLang, t } from "@/lib/i18n";
import {
	checkDureBackendSetup,
	pinDureBackendAgain,
	removeDureBackendProfile,
	repinDureBackend,
	setupDureBackend,
	updateDureBackend,
} from "@/lib/ipc/dureBackendActions";
import {
	type BackendRemovalOutcome,
	type BackendRemovalPlan,
	type BackendRemovalStage,
	readDureBackendRemovalPlan,
	removeDureBackend,
} from "@/lib/ipc/dureBackendRemoval";
import { runAppCommand } from "@/lib/commands/appCommandRunner";
import {
	askBackendRemoval,
	askBackendSetup,
	useBackendActionStore,
} from "@/lib/platform/backendActions";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import type { ServerIdNotice } from "@/lib/ipc/serverIds";
import { useBackendRemovalStore } from "@/lib/platform/backendRemoval";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import {
	NO_PREVIOUS_BACKEND,
	usePreviousBackendStore,
} from "@/lib/platform/previousBackend";
import { useStore } from "@/store";
import type { SshHostConfig } from "@/types";
import { BackendsPage } from "./BackendsPage";
import { useBackendsPageShown } from "./useBackendsPageState";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import { previousBackendFixture } from "@/test/previousBackendFixture";
import {
	testDureBackendProfile,
	testDureBackendRouteAuthority,
} from "@/test/dureBackendRouteFixtures";
import type { AutomationSchedule } from "@/lib/automations/scheduleContract";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import type { SchedulePutIntent } from "@/lib/ipc/dureSchedule";

vi.mock("@/lib/commands/appCommandRunner", () => ({ runAppCommand: vi.fn() }));
vi.mock("@/lib/platform/externalOpen", () => ({
	openExternalUrl: vi.fn(async () => {}),
}));
vi.mock("@/lib/ipc/dureBackendActions", () => ({
	checkDureBackendSetup: vi.fn(),
	setupDureBackend: vi.fn(),
	updateDureBackend: vi.fn(),
	repinDureBackend: vi.fn(),
	pinDureBackendAgain: vi.fn(),
	removeDureBackendProfile: vi.fn(async () => ({ kind: "done", version: null })),
}));
vi.mock("@/lib/ipc/dureBackendRemoval", () => ({
	readDureBackendRemovalPlan: vi.fn(),
	removeDureBackend: vi.fn(),
}));
vi.mock("@/lib/ssh/sshHostTrust", () => ({
	askOnSshKeyCard: vi.fn(),
	sshKeyCardAnswered: vi.fn(),
}));
import { askOnSshKeyCard, sshKeyCardAnswered } from "@/lib/ssh/sshHostTrust";
const catalog = vi.hoisted(() => ({
	read: vi.fn(async (): Promise<unknown[]> => []),
}));
vi.mock("@/lib/ipc/dureBackendProfiles", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/dureBackendProfiles")>()),
	listDureBackendProfilesIfAny: catalog.read,
}));

const messages = vi.hoisted(() => ({
	read: vi.fn(async (): Promise<unknown> => {
		throw new Error("no backend here");
	}),
}));
vi.mock("@/lib/ipc/dureClientLinkConsents", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/dureClientLinkConsents")>()),
	readClientLinkConsents: messages.read,
}));

const ids = vi.hoisted(() => ({
	notices: vi.fn(async (): Promise<ServerIdNotice[]> => []),
	confirm: vi.fn(async (_notice: ServerIdNotice) => {}),
}));
vi.mock("@/lib/ipc/serverIds", () => ({
	serverIdNotices: ids.notices,
	confirmServerId: ids.confirm,
}));
const schedules = vi.hoisted(() => ({
	list: vi.fn(async (): Promise<unknown> => {
		throw new Error("no backend here");
	}),
	put: vi.fn(
		async (
			_intent: SchedulePutIntent,
			_authority: DureBackendRouteAuthorityV1,
		): Promise<unknown> => {
			throw new Error("no backend here");
		},
	),
}));
vi.mock("@/lib/ipc/dureSchedule", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/dureSchedule")>()),
	createScheduleClient: vi.fn(() => ({
		list: schedules.list,
		put: schedules.put,
	})),
}));

const remote = { host: "build.example.test", port: 2222, user: "dure" };

const sshHost = (
	id: string,
	name: string,
	overrides: Partial<SshHostConfig> = {},
): SshHostConfig => ({
	id,
	name,
	host: `${id}.example.test`,
	port: 22,
	user: "dure",
	auth: "auto",
	...overrides,
});

function show(
	backends: BackendStatus[],
	hosts: SshHostConfig[] = [],
	onClose = () => {},
	shown?: string,
) {
	useStore.setState({ sshHosts: hosts });
	useBackendCompatibilityStore.setState({
		compatibility: {
			mode: "current",
			comparisonBasis: "runtime-fingerprint",
			frontendBuildId: "0.2.117+front",
			frontendSourceRevision: null,
			frontendWorktreeOverlay: "unknown",
			frontendRuntimeFingerprint: null,
			backend: {
				name: "dure-backend",
				packageVersion: "0.2.117",
				protocolVersion: 1,
				buildId: "0.2.117+back",
				runtimeFingerprint: null,
				features: [],
			},
			missingFeatures: [],
		},
		backends,
	});
	return render(<BackendsPage onClose={onClose} shown={shown} />);
}

const row = (profileId: string) =>
	document.querySelector<HTMLElement>(`[data-backend-row="${profileId}"]`);

const originalPrefs = useStore.getState().notifyPrefs;
const originalUiPrefs = useStore.getState().uiPrefs;
beforeEach(() => {
	setLang("en");
	vi.spyOn(system, "hubDevices").mockResolvedValue([]);
	schedules.list.mockReset().mockRejectedValue(new Error("no backend here"));
	schedules.put.mockReset().mockRejectedValue(new Error("no backend here"));
});
afterEach(() => {
	cleanup();
	vi.restoreAllMocks();
	vi.clearAllMocks();
	useBackendCompatibilityStore.setState({ compatibility: null, backends: [] });
	useBackendActionStore.setState({ runs: {}, stopsAtLogout: {} });
	useBackendRemovalStore.setState({ runs: {}, notBegun: {}, notForgotten: {} });
	useStore.setState({ sshHosts: [], notifyPrefs: originalPrefs, uiPrefs: originalUiPrefs });
});

/** The copy button of the command that lets the account linger. */
const COPY_LINGERING = "Copy sudo loginctl enable-linger $USER";

const hostRow = (hostId: string) =>
	document.querySelector<HTMLElement>(`[data-backend-host-row="${hostId}"]`);
const buttonsOf = (hostId: string) =>
	within(hostRow(hostId) as HTMLElement)
		.queryAllByRole("button")
		.map((button) => button.textContent);

describe("a backend another page sent the person to", () => {
	const two = ["build-vm", "gpu-box"].map((profileId) => ({
		profileId,
		remote,
		kind: "current" as const,
		version: "0.2.117",
	}));

	it("is brought into view and takes the focus, once the list names it", async () => {
		const seen: (string | null)[] = [];
		const original = Element.prototype.scrollIntoView;
		Element.prototype.scrollIntoView = function scroll(this: Element) {
			seen.push(this.getAttribute("data-backend-row"));
		};
		try {
			useBackendCompatibilityStore.setState({ backends: [] });
			render(<BackendsPage onClose={() => {}} shown="gpu-box" />);
			// The rows are final once the catalog is read.
			await act(async () => {});
			expect(seen).toEqual([]);
			act(() => useBackendCompatibilityStore.setState({ backends: two }));
			expect(seen).toEqual(["gpu-box"]);
			expect(document.activeElement?.getAttribute("data-backend-row")).toBe("gpu-box");
		} finally {
			Element.prototype.scrollIntoView = original;
		}
	});
});

describe("BackendsPage", () => {
	it("says how each backend stands, with its release and where it runs", () => {
		show([
			{
				profileId: "build-vm",
				remote,
				kind: "outdated",
				reason: "features",
				version: "0.2.90",
			},
			{
				profileId: "old-box",
				remote,
				kind: "outdated",
				reason: "fix",
				version: "0.2.94",
			},
			{
				profileId: "gpu-box",
				remote,
				kind: "behind",
				version: "0.2.110",
			},
			{
				profileId: "staging",
				remote: null,
				kind: "unreachable",
			},
			{
				profileId: "ci",
				remote,
				kind: "current",
				version: "0.2.117",
			},
			{
				profileId: "new",
				remote,
				kind: "checking",
			},
			{
				profileId: "lab",
				remote,
				kind: "replaced",
			},
			{
				profileId: "keys",
				remote,
				kind: "notPinned",
				hostId: null,
			},
		]);

		expect(
			Array.from(document.querySelectorAll("[data-backend-row]"), (element) => [
				element.getAttribute("data-backend-row"),
				element.querySelector('[role="status"]')?.textContent,
			]),
		).toEqual([
			["build-vm", "Outdated"],
			["old-box", "Outdated"],
			["lab", "Replaced"],
			["keys", "No host key"],
			["staging", "Can't be reached"],
			["gpu-box", "Update available"],
			["ci", "Up to date"],
			["new", "Checking…"],
		]);
		expect(row("build-vm")?.textContent).toContain("Dure 0.2.90");
		expect(row("build-vm")?.textContent).toContain(
			"dure@build.example.test:2222",
		);
		expect(row("build-vm")?.textContent).toContain(
			"It lacks features this app uses.",
		);
		expect(row("old-box")?.textContent).toContain(
			"Dure 0.2.95 has a fix it lacks.",
		);
		expect(row("gpu-box")?.textContent).toContain("Dure 0.2.117 is out.");
		expect(row("staging")?.textContent).toContain(
			"If it was updated from another computer, pin it again on this one.",
		);
		expect(
			Array.from(row("staging")?.querySelectorAll("button") ?? [], (button) =>
				button.textContent?.trim(),
			),
		).toEqual([
			"Try again",
			"How to pin it again",
			"Remove backend…",
			"Forget it on this computer…",
		]);
		expect(row("lab")?.textContent).toContain(
			"A new backend runs on its host now",
		);
		expect(
			Array.from(row("ci")?.querySelectorAll("button") ?? [], (button) =>
				button.textContent?.trim(),
			),
		).toEqual(["Remove backend…"]);
		// Not linked to a Host: the line and how to pin it again, no button.
		expect(row("keys")?.textContent).toContain(
			"Dure no longer trusts a key for this server, so this backend won't connect.",
		);
		expect(
			Array.from(row("keys")?.querySelectorAll("button") ?? [], (button) =>
				button.textContent?.trim(),
			),
		).toEqual(["How to pin it again", "Forget it on this computer…"]);
		fireEvent.click(
			within(row("keys") as HTMLElement).getByRole("button", {
				name: "How to pin it again",
			}),
		);
		expect(openExternalUrl).toHaveBeenLastCalledWith(
			"https://docs.dureai.dev/en/cli-and-automation#add-a-remote-backend",
		);
	});

	it("says how long a backend has been waiting for the older one, and where to look", () => {
		show([
			{
				profileId: "gpu-box",
				remote,
				kind: "waiting",
				sinceMs: Date.now() - 3 * 60_000 - 5_000,
				previousRelease: "0.2.146",
				version: "0.2.150",
			},
		]);

		const text = row("gpu-box")?.textContent;
		expect(text).toContain("Waiting for the older backend to end · 3 min");
		expect(text).toContain(
			"The new Dure backend on gpu-box has been waiting 3 min for the older one (Dure 0.2.146) to end. " +
				"Until then it can't change anything, such as start an agent. To see why, run this on gpu-box:",
		);
		expect(text).toContain("dure backend previous");
		// The line says it all, and nothing here ends the wait.
		expect(row("gpu-box")?.querySelector('[role="status"]')).toBeNull();
		expect(screen.queryByRole("button", { name: /update|pin/i })).toBeNull();
	});

	it("names the jump host that stopped the way to a backend, and why, instead of the pin", () => {
		const reasons = {
			refused:
				"Couldn't reach the server through ops@bastion-2: the connection was refused.",
			timedOut:
				"Couldn't reach the server through ops@bastion-2: it didn't answer in time.",
			notFound:
				"no address was found for that name. Check the name in your SSH config.",
			// What to do names the machine, never the server's by mistake.
			untrusted: "Connect to ops@bastion-2 once with ssh",
			hostKey: "Ask whoever runs ops@bastion-2 whether the key was changed.",
			signIn: "the user and key your SSH config uses for ops@bastion-2.",
		} as const;
		const failures = Object.keys(reasons) as (keyof typeof reasons)[];
		show(
			[
				...[...failures, "other" as const].map((failure) => ({
					name: "ops@bastion-2",
					failure,
				})),
				{ failure: "unclear" as const },
			].map((jumpHost) => ({
				profileId: jumpHost.failure,
				remote,
				kind: "unreachable",
				jumpHost,
			})),
		);

		for (const failure of failures) {
			expect(row(failure)?.textContent).toContain(reasons[failure]);
			expect(row(failure)?.textContent).not.toContain("pin it again");
		}
		expect(row("other")?.textContent).toContain(
			"Couldn't reach the server through ops@bastion-2. The app asks again",
		);
		expect(row("unclear")?.textContent).toContain(
			"Dure can't tell whether one of them or the server itself stopped the connection.",
		);
	});

	it("opens the update steps from a backend that needs an update", () => {
		show([
			{
				profileId: "gpu-box",
				remote,
				kind: "behind",
				version: "0.2.110",
			},
		]);

		fireEvent.click(screen.getByRole("button", { name: "How to update it" }));

		expect(openExternalUrl).toHaveBeenCalledWith(
			"https://docs.dureai.dev/en/cli-and-automation#update-a-backend",
		);
	});

	it("says how to let a backend's agents keep running when the host refused an update for it", async () => {
		vi.mocked(updateDureBackend).mockResolvedValue({
			kind: "refused",
			code: "backend_install_lingering_refused",
			message: "that host ends this user's processes at logout",
		});
		show([{ profileId: "gpu-box", remote, kind: "behind", version: "0.2.110" }]);

		fireEvent.click(screen.getByRole("button", { name: "Update" }));
		await act(async () => {});
		expect(row("gpu-box")?.textContent).toContain(
			"This host ends dure's processes at logout, and only an administrator can let them keep running. Run this there once as dure, then try again:",
		);
		expect(
			within(row("gpu-box")!).getByRole("button", { name: COPY_LINGERING }),
		).toBeTruthy();
		expect(row("gpu-box")?.querySelector(".text-destructive")).not.toBeNull();
		expect(screen.getByRole("button", { name: "Update" })).toBeTruthy();
	});

	it("pins a replaced backend again from its row", async () => {
		let finish: () => void = () => {};
		vi.mocked(repinDureBackend).mockImplementation(
			() =>
				new Promise((resolve) => {
					finish = () => resolve({ kind: "done", version: null });
				}),
		);
		show([
			{
				profileId: "lab",
				remote,
				kind: "replaced",
			},
		]);

		fireEvent.click(screen.getByRole("button", { name: "Pin again" }));

		expect(repinDureBackend).toHaveBeenCalledWith("lab");
		expect(row("lab")?.getAttribute("data-action")).toBe("repin");
		expect(row("lab")?.textContent).toContain(
			"Connecting to the backend running on its host…",
		);
		expect(screen.getByRole("button", { name: "Pinning again…" })).toBeTruthy();
		await act(async () => finish());
		expect(row("lab")?.textContent).toContain(
			"Pinned again to the backend running on its host.",
		);
		// Until the watch reads it anew, the backend is being checked, not
		// still replaced.
		expect(row("lab")?.querySelector('[role="status"]')?.textContent).toBe(
			"Checking…",
		);
		expect(row("lab")?.querySelector("button")).toBeNull();
	});

	it("says which check kept a replaced backend from being pinned again by itself, and still offers Pin again", () => {
		show([
			{
				profileId: "other-install",
				remote,
				kind: "replaced",
				failedCheck: { check: "otherInstall" },
			},
			{
				profileId: "older-release",
				remote,
				kind: "replaced",
				failedCheck: {
					check: "olderRelease",
					releases: { running: "0.2.120", pinned: "0.2.131" },
				},
			},
			{
				profileId: "older-unnamed",
				remote,
				kind: "replaced",
				failedCheck: { check: "olderRelease" },
			},
			{ profileId: "unchecked", remote, kind: "replaced" },
		]);

		const lines = (profileId: string) => row(profileId)?.textContent ?? "";
		expect(lines("other-install")).toContain(
			"A different install of Dure runs on its host now, so it wasn't pinned again by itself.",
		);
		expect(lines("older-release")).toContain(
			"Its host now runs Dure 0.2.120, older than 0.2.131 pinned here, so it wasn't pinned again by itself. If you trust it, pin it again.",
		);
		expect(lines("older-unnamed")).toContain(
			"Its host now runs an older Dure release than the one pinned here, so it wasn't pinned again by itself.",
		);
		expect(lines("unchecked")).toContain(
			"A new backend runs on its host now, for example after an update from another computer.",
		);
		for (const profileId of [
			"other-install",
			"older-release",
			"older-unnamed",
			"unchecked",
		]) {
			expect(
				within(row(profileId) as HTMLElement).getByRole("button", {
					name: "Pin again",
				}),
			).toBeTruthy();
		}
	});

	it("says when another computer updated a backend and this computer pinned it again by itself", () => {
		const atMs = new Date(2026, 11, 16, 14, 5).getTime();
		vi.useFakeTimers({ toFake: ["Date"] });
		vi.setSystemTime(new Date(2026, 11, 16, 18, 0));
		try {
			show([
				{
					profileId: "build-vm",
					remote,
					kind: "current",
					version: "0.2.141",
					updatedElsewhere: { release: "0.2.141", atMs },
				},
				{ profileId: "own-pin", remote, kind: "current", version: "0.2.141" },
			]);
		} finally {
			vi.useRealTimers();
		}

		const note = row("build-vm")?.querySelector("[data-updated-elsewhere]");
		expect(note?.textContent).toBe(
			`Updated elsewhere to 0.2.141 · ${new Intl.DateTimeFormat("en", { hour: "numeric", minute: "2-digit" }).format(atMs)}`,
		);
		expect(
			row("own-pin")?.querySelector("[data-updated-elsewhere]"),
		).toBeNull();
	});

	it("points a different backend to adding it again, and keeps Pin again to retry a failed connection", async () => {
		vi.mocked(repinDureBackend)
			.mockResolvedValueOnce({
				kind: "refused",
				code: "backend_profiles_repin_other_backend",
				message: "that host now runs another backend",
			})
			.mockResolvedValueOnce({
				kind: "refused",
				code: "backend_profiles_add_ssh_failed",
				message: "could not connect to that SSH host",
			});
		show([
			{
				profileId: "lab",
				remote,
				kind: "replaced",
			},
			{
				profileId: "vm",
				remote,
				kind: "replaced",
			},
		]);
		// Rows sort by name within a status, so lab's comes first.
		await act(async () => {
			fireEvent.click(
				screen.getAllByRole("button", { name: "Pin again" })[0] as HTMLElement,
			);
		});
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: "Pin again" }));
		});

		expect(row("lab")?.textContent).toContain(
			"The host now runs a different backend. If you trust it, add it again.",
		);
		const labButtons = Array.from(
			row("lab")?.querySelectorAll("button") ?? [],
			(button) => button.textContent?.trim(),
		);
		expect(labButtons).toEqual(["How to add it again", "Remove backend…"]);
		fireEvent.click(
			screen.getByRole("button", { name: "How to add it again" }),
		);
		expect(openExternalUrl).toHaveBeenLastCalledWith(
			"https://docs.dureai.dev/en/cli-and-automation#add-a-remote-backend",
		);
		expect(row("vm")?.textContent).toContain(
			"The connection to the host failed.",
		);
		expect(
			row("vm")?.querySelector('button[aria-busy="false"]')?.textContent,
		).toBe("Pin again");
	});

	it("offers Pin again anew when the backend is replaced once more", async () => {
		vi.mocked(repinDureBackend).mockResolvedValue({
			kind: "done",
			version: null,
		});
		const replaced: BackendStatus = {
			profileId: "lab",
			remote,
			kind: "replaced",
		};
		show([replaced]);
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: "Pin again" }));
		});
		expect(row("lab")?.textContent).toContain("Pinned again");

		act(() => {
			useBackendCompatibilityStore.setState({
				backends: [{ ...replaced, kind: "current", version: "0.2.117" }],
			});
		});
		act(() => {
			useBackendCompatibilityStore.setState({ backends: [replaced] });
		});

		expect(row("lab")?.textContent).not.toContain("Pinned again");
		expect(screen.getByRole("button", { name: "Pin again" })).toBeTruthy();
	});

	it("says so when no SSH backend is configured", () => {
		show([]);
		expect(screen.getByText("No SSH backends")).toBeTruthy();
	});
});

describe("BackendsPage with SSH Hosts", () => {
	const build = sshHost("ssh-build", "Build box");
	const gpu = sshHost("ssh-gpu", "GPU");
	const laptop = sshHost("ssh-laptop", "Laptop", { auth: "password" });
	const pinned = (address = build.host) =>
		testDureBackendProfile("build", "ssh", {
			target: {
				source: "ssh",
				hostId: "build",
				appHostId: build.id,
				remote: { host: address, port: 22, user: "dure" },
			},
		});
	const linked: BackendStatus = {
		profileId: "build",
		remote,
		kind: "current",
		version: "0.2.117",
	};
	/** Shows the page over `profiles`, once the catalog is read. */
	async function showRead(
		profiles: unknown[],
		...args: Parameters<typeof show>
	) {
		catalog.read.mockResolvedValue(profiles);
		const view = show(...args);
		await act(async () => {});
		return view;
	}

	describe("command messages to the phone", () => {
		const name = "Send messages from commands to your phone";
		const phone = { device_id: "phone", label: "My phone" };
		const toggle = (id: string) => within(row(id)!).getByRole("switch", { name });

		it("needs a paired phone and Messages from agents", async () => {
			const view = await showRead([pinned()], [linked], [build]);
			expect(screen.queryByRole("switch", { name })).toBeNull();
			view.unmount();
			vi.mocked(system.hubDevices).mockResolvedValue([phone]);
			useStore.getState().setNotifyPrefs({ agentMessage: false });
			await showRead([pinned()], [linked], [build]);
			expect(screen.queryByRole("switch", { name })).toBeNull();
			await act(async () => useStore.getState().setNotifyPrefs({ agentMessage: true }));
			expect(toggle("build").getAttribute("aria-checked")).toBe("true");
			expect(row("build")?.textContent).not.toContain("Turning it off here");
			expect(row("build")?.textContent).not.toContain("paired with");
			act(() => useStore.getState().setNotifyPrefs({ enabled: false }));
			expect(screen.queryByRole("switch", { name })).toBeNull();
		});

		it("switches both Hosts of a backend together from either row", async () => {
			vi.mocked(system.hubDevices).mockResolvedValue([phone]);
			const twin = sshHost("ssh-twin", "Twin", { host: build.host });
			const second = testDureBackendProfile("twin", "ssh", {
				target: { source: "ssh", hostId: "twin", appHostId: twin.id,
					remote: { host: build.host, port: 22, user: "dure" } },
			});
			await showRead([pinned(), second], [linked, { ...linked, profileId: "twin" }], [build, twin]);
			expect(row("build")?.textContent).toContain("Turning it off here turns it off for Twin too.");
			expect(row("twin")?.textContent).toContain("Turning it off here turns it off for Build box too.");
			fireEvent.click(toggle("twin"));
			expect(toggle("build").getAttribute("aria-checked")).toBe("false");
			expect(row("build")?.textContent).toContain("Turning it on here turns it on for Twin too.");
			expect(row("build")?.textContent).not.toContain("Turning it off here");
			expect([...useStore.getState().notifyPrefs.commandMessagesOff].sort()).toEqual(["build", "twin"]);
			fireEvent.click(toggle("build"));
			expect(toggle("twin").getAttribute("aria-checked")).toBe("true");
			expect(useStore.getState().notifyPrefs.commandMessagesOff).toEqual([]);
		});

		it("drops the ID of a server that is gone at the next save, and keeps the others'", async () => {
			vi.mocked(system.hubDevices).mockResolvedValue([phone]);
			const gpu = sshHost("ssh-gpu", "GPU", { host: "gpu.example" });
			const other = testDureBackendProfile("gpu", "ssh", {
				target: { source: "ssh", hostId: "gpu", appHostId: gpu.id,
					remote: { host: "gpu.example", port: 22, user: "dure" } },
			});
			useStore.getState().setNotifyPrefs({ commandMessagesOff: ["gone", "gpu"] });
			await showRead([pinned(), other], [linked, { ...linked, profileId: "gpu" }], [build, gpu]);
			fireEvent.click(toggle("build"));
			expect(useStore.getState().notifyPrefs.commandMessagesOff).toEqual(["gpu", "build"]);
			fireEvent.click(toggle("build"));
			expect(useStore.getState().notifyPrefs.commandMessagesOff).toEqual(["gpu"]);
		});

		it("stays away while the profiles can't be read", async () => {
			vi.mocked(system.hubDevices).mockResolvedValue([phone]);
			catalog.read.mockRejectedValue({ code: "backend_transport_reference_unavailable" });
			show([linked], [build]);
			await act(async () => {});
			expect(row("build")).toBeTruthy();
			expect(screen.queryByRole("switch", { name })).toBeNull();
		});

		it("shows a direct pairing the phone reported for this Host", async () => {
			vi.mocked(system.hubDevices).mockResolvedValue([{
				...phone, held_hosts: [{ box_id: build.id, device_id: "there" }],
			}]);
			await showRead([pinned()], [linked], [build]);
			expect(row("build")?.textContent).toContain("My phone is paired with Build box itself and still gets them from there.");
		});

		it("names a phone the server already listed without asking it again", async () => {
			vi.mocked(system.hubDevices).mockResolvedValue([phone]);
			const list = vi.spyOn(hostPhones, "hubHostPhones").mockResolvedValue({
				state: "on", devices: [{ device_id: "second", label: "Field phone" }, { device_id: "third", label: "Tablet" }],
			});
			const hook = renderHook(() => useServerPhones(false));
			await act(async () => { await hook.result.current.devices("build"); });
			hook.unmount();
			await showRead([pinned()], [linked], [build]);
			expect(list).toHaveBeenCalledOnce();
			expect(row("build")?.textContent).toContain("Field phone and Tablet are paired with Build box itself and still get them from there.");
		});
	});

	it("leaves what this computer's backend holds out of every row while an older one is in its way", async () => {
		const unreadable =
			"This app can't read what this computer's backend holds now. It tries again by itself.";
		const { container } = await showRead([pinned()], [linked], [build]);
		expect(container.textContent).toContain(unreadable);
		act(() =>
			usePreviousBackendStore.setState({ shown: previousBackendFixture() }),
		);
		expect(container.textContent).not.toContain(unreadable);
		expect(container.textContent).toContain("so 0.2.144 can't take over");
		expect(row("build")?.textContent).toContain("Up to date");
		act(() =>
			usePreviousBackendStore.setState({ shown: NO_PREVIOUS_BACKEND }),
		);
		expect(container.textContent).toContain(unreadable);
	});

	it("names each backend after its Host, then lists the Hosts without one on a quiet line", async () => {
		await showRead([pinned()], [linked], [laptop, gpu, build]);

		expect(row("build")?.textContent).toContain("Build box");
		expect(
			Array.from(document.querySelectorAll("[data-backend-host-row]"), (element) =>
				element.getAttribute("data-backend-host-row"),
			),
		).toEqual(["ssh-gpu", "ssh-laptop"]);
		expect(hostRow("ssh-gpu")?.textContent).toBe("GPUNo backendSet up…");
		// A password Host says why, whole, and offers to change it.
		expect(hostRow("ssh-laptop")?.textContent).toContain(
			"Signs in with a password, which only this app holds.",
		);
		expect(buttonsOf("ssh-laptop")).toEqual(["Edit host"]);
	});

	const keyless: BackendStatus = {
		profileId: "build",
		remote,
		kind: "notPinned",
		hostId: build.id,
	};
	const fingerprint = `SHA256:${"b".repeat(43)}`;

	it("pins a backend that pins no host key again once the person accepts its Host's key on the card", async () => {
		let answer: (value: "accepted" | "declined") => void = () => {};
		vi.mocked(askOnSshKeyCard).mockResolvedValue({ state: "waiting", fingerprint });
		vi.mocked(sshKeyCardAnswered).mockImplementation(
			() =>
				new Promise((resolve) => {
					answer = resolve;
				}),
		);
		vi.mocked(pinDureBackendAgain).mockResolvedValue({ kind: "done", version: null });
		const onClose = vi.fn();
		await showRead([pinned()], [keyless], [build], onClose);

		expect(row("build")?.querySelector('[role="status"]')?.textContent).toBe(
			"No host key",
		);
		expect(row("build")?.textContent).toContain(
			"Accept the server's key on its Host, then pin the backend again.",
		);
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: "Pin again…" }));
		});

		// The card stands in front with the key's fingerprint; Settings gives
		// way to it, and nothing is pinned yet.
		expect(askOnSshKeyCard).toHaveBeenCalledWith(build);
		expect(sshKeyCardAnswered).toHaveBeenCalledWith(build.id, fingerprint);
		expect(onClose).toHaveBeenCalledTimes(1);
		expect(pinDureBackendAgain).not.toHaveBeenCalled();
		expect(row("build")?.textContent).toContain(
			"Waiting for your answer on Build box's key card…",
		);
		await act(async () => answer("accepted"));

		expect(pinDureBackendAgain).toHaveBeenCalledWith(build.id, "build");
		expect(row("build")?.textContent).toContain(
			"Pinned again to the key Dure trusts for its server.",
		);
	});

	it("offers no messages or relays on a backend that must be pinned again", async () => {
		for (const status of [keyless, { profileId: "build", remote, kind: "replaced" } as const]) {
			await showRead([pinned()], [status], [build]);
			expect(row("build")?.querySelector("[data-backend-messages]")).toBeNull();
			expect(row("build")?.querySelector("[data-backend-relays]")).toBeNull();
			expect(
				within(row("build") as HTMLElement).queryByRole("button", { name: "Turn on…" }),
			).toBeNull();
			cleanup();
		}
		// Once it can be used again, its agents' line comes back.
		await showRead([pinned()], [linked], [build]);
		expect(row("build")?.querySelector("[data-backend-messages]")).not.toBeNull();
	});

	it("leaves the row as it was when the person declines the key", async () => {
		vi.mocked(askOnSshKeyCard).mockResolvedValue({ state: "waiting", fingerprint });
		vi.mocked(sshKeyCardAnswered).mockResolvedValue("declined");
		await showRead([pinned()], [keyless], [build]);

		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: "Pin again…" }));
		});

		expect(pinDureBackendAgain).not.toHaveBeenCalled();
		expect(row("build")?.getAttribute("data-action")).toBeNull();
		expect(row("build")?.querySelector('[role="status"]')?.textContent).toBe(
			"No host key",
		);
		expect(
			row("build")?.querySelector('button[aria-busy="false"]')?.textContent,
		).toBe("Pin again…");
	});

	it("says why the CLI refused, and keeps Pin again… to try once more", async () => {
		vi.mocked(askOnSshKeyCard).mockResolvedValue({ state: "declined" });
		vi.mocked(pinDureBackendAgain).mockResolvedValue({
			kind: "refused",
			code: "backend_profiles_add_host_key_unknown",
			message: "no key is trusted for that SSH host",
		});
		await showRead([pinned()], [keyless], [build]);

		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: "Pin again…" }));
		});

		expect(sshKeyCardAnswered).not.toHaveBeenCalled();
		expect(row("build")?.textContent).toContain(
			"Dure doesn't trust a key for this server yet. Accept its key on its Host, then try again.",
		);
		expect(row("build")?.textContent).toContain("no key is trusted for that SSH host");
		expect(
			row("build")?.querySelector('button[aria-busy="false"]')?.textContent,
		).toBe("Pin again…");
	});

	it("offers Set up again where the backend was set up for the Host's earlier address", async () => {
		await showRead([pinned("old.example.test")], [linked], [build]);

		expect(row("build")?.textContent).toContain("build");
		expect(hostRow("ssh-build")?.textContent).toContain("Moved");
		expect(hostRow("ssh-build")?.textContent).toContain(
			"Its backend was set up for the address it had before.",
		);
		expect(screen.getByRole("button", { name: "Set up…" })).toBeTruthy();
	});

	it("says why a Host whose backend is gone can't have another, and offers to forget it", async () => {
		await showRead(
			[pinned()],
			[{ profileId: "build", remote, kind: "gone" }],
			[{ ...build, auth: "password" }],
		);

		const text = hostRow("ssh-build")?.textContent;
		expect(text).toContain("No backend there any more");
		expect(text).toContain(t("settings.backends.host.password"));
		expect(buttonsOf("ssh-build")).toEqual(["Edit host", "Forget it on this computer…"]);
	});

	it("offers Set up, as the profile it has, on a Host whose backend is gone, and no messages", async () => {
		vi.mocked(checkDureBackendSetup).mockReturnValue(new Promise(() => {}));
		const stray = testDureBackendProfile("stray", "ssh");
		await showRead(
			[pinned(), stray],
			[
				{ profileId: "build", remote, kind: "gone" },
				{ profileId: "stray", remote, kind: "gone" },
			],
			[build],
		);

		expect(hostRow("ssh-build")?.textContent).toBe(
			"Build boxNo backend there any moreSet up…The server answers, but Dure isn't installed on it. Set it up again to use it here.Forget it on this computer…",
		);
		expect(row("build")).toBeNull();
		// A profile of no Host here says the same, with the steps instead.
		expect(row("stray")?.textContent).toContain("No backend there any more");
		expect(row("stray")?.textContent).not.toContain("essages");
		expect(
			within(row("stray") as HTMLElement)
				.getAllByRole("button")
				.map((button) => button.textContent),
		).toEqual(["How to set one up", "Forget it on this computer…"]);

		fireEvent.click(screen.getByRole("button", { name: "Set up…" }));
		expect(checkDureBackendSetup).toHaveBeenCalledWith("ssh-build", "build");
	});

	it("leads to the Host's row, which sets it up again, where the backend is gone", async () => {
		const original = Element.prototype.scrollIntoView;
		Element.prototype.scrollIntoView = () => {};
		try {
			const gone: BackendStatus[] = [
				{ profileId: "build", remote, kind: "gone" },
				{ profileId: "stray", remote, kind: "gone" },
			];
			const profiles = [pinned(), testDureBackendProfile("stray", "ssh")];
			await showRead(profiles, gone, [gpu, build], undefined, "build");
			expect(document.activeElement).toBe(hostRow("ssh-build"));
			// The person goes on elsewhere, and the backend is set up meanwhile.
			const elsewhere = screen.getAllByRole("button")[0];
			elsewhere.focus();
			await act(async () => useBackendCompatibilityStore.setState({ backends: [linked] }));
			expect(row("build")).toBeTruthy();
			expect(document.activeElement).not.toBe(row("build"));
			cleanup();

			// A profile of no Host here has a row of its own.
			await showRead(profiles, gone, [gpu, build], undefined, "stray");
			expect(document.activeElement).toBe(row("stray"));
		} finally {
			Element.prototype.scrollIntoView = original;
		}
	});

	it("never says a Host has no backend before the catalog is read, or when it can't be", async () => {
		catalog.read.mockReturnValue(new Promise(() => {}));
		show([linked], [build, gpu]);
		await act(async () => {});
		expect(document.querySelector("[data-backend-host-row]")).toBeNull();
		cleanup();

		catalog.read.mockRejectedValue({ code: "backend_transport_reference_unavailable" });
		show([linked], [build, gpu]);
		await act(async () => {});
		expect(hostRow("ssh-gpu")?.textContent).toContain(
			"This computer's backend profiles can't be read now",
		);
		expect(hostRow("ssh-gpu")?.textContent).not.toContain("No backend");
		expect(screen.queryByRole("button", { name: "Set up…" })).toBeNull();
	});

	it("offers Set up on the Host that shares the address of another Host's backend, whose row stays usable", async () => {
		const twin = sshHost("ssh-build-2", "Build 2", { host: build.host });
		await showRead([pinned()], [linked], [build, twin]);

		// Build box has one row, its backend's, as without a second Host there.
		expect(hostRow("ssh-build")).toBeNull();
		const backendRow = row("build");
		expect(backendRow?.textContent).toContain("Build box");
		expect(backendRow?.textContent).toContain("0.2.117");
		expect(backendRow?.textContent).not.toContain("Address shared");
		expect(backendRow?.querySelector("[data-backend-messages]")).not.toBeNull();

		const twinRow = hostRow("ssh-build-2");
		expect(twinRow?.textContent).toContain("Address shared");
		expect(twinRow?.textContent).toContain(
			"Build box has the same address, and the backend there isn't set up for this Host.",
		);
		expect(twinRow?.textContent).not.toContain("No backend");
		expect(within(twinRow!).getByRole("button", { name: "Set up…" })).toBeTruthy();
	});

	it("names the other Host on each of two rows that reach one backend, whose messages are on", async () => {
		const twin = sshHost("ssh-build-2", "Build 2", { host: build.host });
		const second = testDureBackendProfile("build-2", "ssh", {
			target: {
				source: "ssh",
				hostId: "build-2",
				appHostId: twin.id,
				remote: { host: build.host, port: 22, user: "dure" },
			},
		});
		messages.read.mockResolvedValue({
			asks: "presence",
			keyUsable: true,
			consents: [
				{
					profileId: "build",
					scope: "any",
					grantedVia: "presence",
					grantedAtMs: 1,
					holds: true,
					alsoFor: ["build-2"],
				},
			],
			relays: null,
		});
		await showRead(
			[pinned(), second],
			["build", "build-2"].map((profileId): BackendStatus => ({
				...linked,
				profileId,
				remote: { host: build.host, port: 22, user: "dure" },
			})),
			[build, twin],
		);
		const line = (profileId: string) =>
			row(profileId)?.querySelector("[data-backend-messages]");

		expect(line("build")?.textContent).toContain("Agents there may message any of your agents.");
		expect(line("build")?.textContent).toContain("Also on for Build 2 (same backend).");
		expect(line("build-2")?.textContent).toContain(
			"Messages from this backend are on, through Build box.",
		);
	});

	it.each([
		[1, "1 schedule from before is paused."],
		[3, "3 schedules from before are paused."],
		[0, null],
	] as const)(
		"shows a state row with one button after the message line for %i removal-paused schedules",
		async (count, text) => {
			useStore.setState({ uiPrefs: { ...originalUiPrefs } });
			const authority = testDureBackendRouteAuthority(
				"backend-build",
				"g1",
				"build",
			);
			const makePaused = (index: number): AutomationSchedule => ({
				schemaVersion: 1,
				scheduleId: `daily-${index}`,
				revision: 7 + index,
				name: `Daily ${index}`,
				enabled: false,
				pausedByRemoval: true,
				expression: "0 9 * * *",
				timezone: "UTC",
				createdAtMs: 1,
				updatedAtMs: 2,
				runTemplate: {
					projectId: "proj-1",
					providerId: "claude",
					prompt: "Run",
				},
			});
			const paused = Array.from({ length: count }, (_, index) =>
				makePaused(index + 1),
			);
			const manualPause: AutomationSchedule = {
				...makePaused(99),
				scheduleId: "manual-only",
				pausedByRemoval: undefined,
			};
			messages.read.mockResolvedValue({
				asks: "presence",
				keyUsable: true,
				consents: [],
				relays: null,
			});
			schedules.list.mockResolvedValue({
				authority,
				schedules: [...paused, manualPause],
				complete: true,
			});
			await showRead([pinned()], [linked], [build]);
			await act(async () => {});

			const buildRow = row("build");
			expect(buildRow).toBeTruthy();
			const pausedRow = buildRow?.querySelector<HTMLElement>(
				"[data-backend-paused-schedules]",
			);
			if (!text) {
				expect(pausedRow).toBeNull();
				return;
			}
			expect(pausedRow?.textContent).toContain(text);
			expect(
				within(pausedRow!).getByRole("button", {
					name: "Turn schedules on again",
				}),
			).toBeTruthy();
			expect(buildRow?.textContent).not.toContain("Automations");
			expect(buildRow?.textContent).not.toContain("dure schedule");
			// Placed in its own row after the message line, before Remove backend…
			const messagesEl = buildRow?.querySelector("[data-backend-messages]");
			const leaveEl = buildRow?.querySelector("[data-leave]");
			expect(messagesEl).toBeTruthy();
			expect(leaveEl).toBeTruthy();
			expect(
				messagesEl!.compareDocumentPosition(pausedRow!) &
					Node.DOCUMENT_POSITION_FOLLOWING,
			).toBeTruthy();
			expect(
				pausedRow!.compareDocumentPosition(leaveEl!) &
					Node.DOCUMENT_POSITION_FOLLOWING,
			).toBeTruthy();

			// Clicking turns on only removal-paused schedules and removes the row.
			schedules.put.mockImplementation(async (intent) => ({
				...makePaused(1),
				scheduleId: intent.scheduleId,
				revision: intent.expectedRevision + 1,
				enabled: true,
				pausedByRemoval: undefined,
			}));
			schedules.list.mockResolvedValueOnce({
				authority,
				schedules: [manualPause],
				complete: true,
			});
			fireEvent.click(
				within(pausedRow!).getByRole("button", {
					name: "Turn schedules on again",
				}),
			);
			await act(async () => {});
			expect(schedules.put).toHaveBeenCalledTimes(count);
			for (const [idx, item] of paused.entries()) {
				expect(schedules.put).toHaveBeenNthCalledWith(
					idx + 1,
					expect.objectContaining({
						scheduleId: item.scheduleId,
						expectedRevision: item.revision,
						enabled: true,
					}),
					authority,
				);
			}
			expect(
				row("build")?.querySelector("[data-backend-paused-schedules]"),
			).toBeNull();
		},
	);

	it("keeps remaining paused schedules with an error on partial failure and retries them", async () => {
		const authority = testDureBackendRouteAuthority(
			"backend-build",
			"g1",
			"build",
		);
		const first: AutomationSchedule = {
			schemaVersion: 1,
			scheduleId: "daily-1",
			revision: 4,
			name: "Daily 1",
			enabled: false,
			pausedByRemoval: true,
			expression: "0 9 * * *",
			timezone: "UTC",
			createdAtMs: 1,
			updatedAtMs: 2,
			runTemplate: { projectId: "p", providerId: "claude", prompt: "One" },
		};
		const second: AutomationSchedule = {
			...first,
			scheduleId: "daily-2",
			revision: 9,
			name: "Daily 2",
		};
		schedules.list
			.mockResolvedValueOnce({
				authority,
				schedules: [first, second],
				complete: true,
			})
			.mockResolvedValueOnce({
				authority,
				schedules: [
					{ ...first, revision: 5, enabled: true, pausedByRemoval: undefined },
					second,
				],
				complete: true,
			})
			.mockResolvedValueOnce({
				authority,
				schedules: [
					{ ...first, revision: 5, enabled: true, pausedByRemoval: undefined },
					{ ...second, revision: 10, enabled: true, pausedByRemoval: undefined },
				],
				complete: true,
			});
		schedules.put
			.mockResolvedValueOnce({ ...first, revision: 5, enabled: true })
			.mockRejectedValueOnce(new Error("temporary"))
			.mockResolvedValueOnce({ ...second, revision: 10, enabled: true });

		await showRead([pinned()], [linked], [build]);
		await act(async () => {});

		const pausedRow = () =>
			row("build")?.querySelector<HTMLElement>(
				"[data-backend-paused-schedules]",
			);
		expect(pausedRow()?.textContent).toContain(
			"2 schedules from before are paused.",
		);

		fireEvent.click(
			within(pausedRow()!).getByRole("button", {
				name: "Turn schedules on again",
			}),
		);
		await act(async () => {});
		expect(pausedRow()?.textContent).toContain(
			"1 schedule from before is paused.",
		);
		expect(pausedRow()?.textContent).toContain(
			"Couldn't turn the schedules on. Try again.",
		);

		fireEvent.click(
			within(pausedRow()!).getByRole("button", {
				name: "Turn schedules on again",
			}),
		);
		await act(async () => {});
		expect(schedules.put).toHaveBeenCalledTimes(3);
		expect(schedules.put).toHaveBeenLastCalledWith(
			expect.objectContaining({
				scheduleId: "daily-2",
				expectedRevision: 9,
				enabled: true,
			}),
			authority,
		);
		expect(pausedRow()).toBeNull();
	});

	it("asks with the room the install needs, then shows the install's stages on the Host's row", async () => {
		vi.mocked(checkDureBackendSetup).mockResolvedValue({
			kind: "checked",
			neededBytes: 1060481024,
			freeBytes: 137763823616,
			stopsAtLogout: false,
			refusal: null,
		});
		let stage: (progress: { stage: "download"; name: string }) => void = () => {};
		vi.mocked(setupDureBackend).mockImplementation(
			(_hostId, _profileId, onStage) =>
				new Promise(() => {
					stage = onStage;
				}),
		);
		await showRead([], [], [gpu]);

		fireEvent.click(screen.getByRole("button", { name: "Set up…" }));
		expect(screen.getByText("Checking GPU…")).toBeTruthy();
		await act(async () => {});
		expect(checkDureBackendSetup).toHaveBeenCalledWith("ssh-gpu", "gpu");
		expect(
			screen.getByText("It needs about 1011 MB in dure's home there; 128 GB is free."),
		).toBeTruthy();
		expect(
			screen.getByText(/Anyone who can log in as dure there controls this backend/),
		).toBeTruthy();

		fireEvent.click(screen.getByRole("button", { name: "Set up" }));
		await act(async () => {});
		expect(setupDureBackend).toHaveBeenCalledWith("ssh-gpu", "gpu", expect.any(Function));
		act(() => stage({ stage: "download", name: "Dure_0.2.117_amd64.deb" }));
		expect(hostRow("ssh-gpu")?.textContent).toContain(
			"Downloading and verifying Dure_0.2.117_amd64.deb…",
		);
		expect(screen.getByRole("button", { name: "Setting up…" })).toBeTruthy();
		// The button and the stage say it; the row's word for no backend waits.
		expect(hostRow("ssh-gpu")?.textContent).not.toContain("No backend");
	});

	const refusedSetup = async (refusal: object) => {
		vi.mocked(checkDureBackendSetup).mockResolvedValue({
			kind: "refused",
			code: "backend_install_ssh_failed",
			message: "the CLI's own words",
			...refusal,
		});
		await showRead([], [], [gpu]);
		fireEvent.click(screen.getByRole("button", { name: "Set up…" }));
		const dialog = await screen.findByRole("dialog");
		await within(dialog).findByRole("button", { name: "Try again" });
		return dialog;
	};

	it("offers another key file when the server refused this one, and checks again once it's saved", async () => {
		const dialog = await refusedSetup({ login: { reason: "keyRejected" } });
		expect(dialog.textContent).toContain("The server accepted none of this computer's SSH keys.");
		expect(dialog.textContent).toContain("Check the key file with Edit host");
		expect(dialog.textContent).not.toContain("the CLI's own words");
		expect(dialog.textContent).not.toContain("Check that it's on");

		fireEvent.click(within(dialog).getByRole("button", { name: "Edit host" }));
		const edit = screen.getByRole("dialog", { name: "Edit SSH Host" });
		vi.mocked(checkDureBackendSetup).mockClear();
		fireEvent.click(within(edit).getByRole("button", { name: "Cancel" }));
		expect(checkDureBackendSetup).toHaveBeenCalledWith(gpu.id, expect.any(String));
	});

	it("gives the command that closes a key file its own line to copy", async () => {
		const command = "icacls 'C:\\keys\\lab' /inheritance:r";
		const dialog = await refusedSetup({ login: { reason: "keyFileOpen", keyFile: "C:\\keys\\lab", command } });
		expect(dialog.textContent).toContain("can open the key file C:\\keys\\lab, so ssh doesn't use it");
		expect(within(dialog).getByRole("button", { name: /icacls/ }).textContent).toBe(command);
		expect(within(dialog).queryByRole("button", { name: "Edit host" })).toBeNull();
	});

	it("says what to check when the server shows another key", async () => {
		const dialog = await refusedSetup({ serverKeyRefused: true });
		expect(dialog.textContent).toContain("isn't the one Dure trusts");
		expect(dialog.textContent).toContain("Use Connect to check its new key and replace the old one. Then try again.");
		expect(within(dialog).queryByRole("button", { name: "Edit host" })).toBeNull();
		fireEvent.click(within(dialog).getByRole("button", { name: "Connect" }));
		expect(runAppCommand).toHaveBeenCalledWith({ command: "open-ssh-terminal", hostId: gpu.id });
		expect(screen.queryByRole("dialog")).toBeNull();
		expect(dialog.textContent).not.toContain("the CLI's own words");
	});

	it("keeps the CLI's words under Details for a refused sign-in it gives no case for", async () => {
		const dialog = await refusedSetup({ login: { reason: "other" } });
		expect(within(dialog).getByText("the CLI's own words").closest("details")).not.toBeNull();
	});

	it("checks the Host as it was saved, and edits that one again", async () => {
		const dialog = await refusedSetup({ login: { reason: "keyRejected" } });
		fireEvent.click(within(dialog).getByRole("button", { name: "Edit host" }));
		act(() => useStore.setState({ sshHosts: [{ ...gpu, user: "mina" }] }));
		fireEvent.click(within(screen.getByRole("dialog", { name: "Edit SSH Host" })).getByRole("button", { name: "Cancel" }));

		const again = await screen.findByRole("dialog");
		await within(again).findByRole("button", { name: "Edit host" });
		expect(again.textContent).toContain("Anyone who can log in as mina");
		fireEvent.click(within(again).getByRole("button", { name: "Edit host" }));
		expect(screen.getByDisplayValue("mina")).toBeTruthy();
	});

	it.each([
		["a key that was rejected", { login: { reason: "keyRejected" } }, "Check the key file with Edit host", true],
		["another server key", { serverKeyRefused: true }, "Use Connect to check its new key", false],
	] as const)("pins a saved backend again from its Host after %s", async (_what, refusal, step, edits) => {
		vi.mocked(updateDureBackend).mockResolvedValueOnce({
			kind: "refused",
			code: "backend_install_ssh_failed",
			message: "run dure profiles add build --host ssh-build",
			...refusal,
		});
		await showRead([pinned()], [{ profileId: "build", remote, kind: "behind", version: "0.2.1" }], [build]);
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: "Update" }));
		});

		expect(row("build")?.textContent).toContain(step);
		expect(row("build")?.textContent).toContain("Then press Pin again to take the key and sign-in from the Host.");
		expect(within(row("build") as HTMLElement).queryByRole("button", { name: "Connect" }) !== null).toBe(!edits);
		expect(screen.queryByRole("button", { name: "How to update it" })).toBeNull();
		expect(row("build")?.textContent).not.toContain("dure profiles add");
		expect(screen.queryByRole("button", { name: "Edit host" }) !== null).toBe(edits);
		expect(screen.queryByRole("button", { name: "Update" })).toBeNull();
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: "Pin again…" }));
		});
		expect(pinDureBackendAgain).toHaveBeenCalledWith("ssh-build", "build");
	});

	it("keeps Pin again… once the server that refused can't be read either", async () => {
		vi.mocked(updateDureBackend).mockResolvedValueOnce({
			kind: "refused",
			code: "backend_install_ssh_failed",
			message: "another account owns the key file",
			login: { reason: "other" },
		});
		const behind = { profileId: "build", remote, kind: "behind", version: "0.2.1" } as const;
		await showRead([pinned()], [behind], [build]);
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: "Update" }));
		});
		act(() =>
			useBackendCompatibilityStore.setState({
				backends: [{ profileId: "build", remote, kind: "unreachable" }],
			}),
		);

		expect(row("build")?.textContent).toContain("accepted none of this computer's SSH keys");
		expect(screen.getByText("another account owns the key file").closest("details")).not.toBeNull();
		expect(screen.getByRole("button", { name: "Edit host" })).toBeTruthy();
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: "Pin again…" }));
		});
		expect(pinDureBackendAgain).toHaveBeenCalledWith("ssh-build", "build");
	});

	it.each([
		["a wrong key file", "failed"],
		["a declined key card", "declined"],
	])("still offers Pin again… on a server that can't be read after %s", async (_why, ends) => {
		vi.mocked(updateDureBackend).mockResolvedValueOnce({
			kind: "refused",
			code: "backend_install_ssh_failed",
			message: "the server accepted no key",
			login: { reason: "other" },
		});
		const behind = { profileId: "build", remote, kind: "behind", version: "0.2.1" } as const;
		await showRead([pinned()], [behind], [build]);
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: "Update" }));
		});
		act(() =>
			useBackendCompatibilityStore.setState({
				backends: [{ profileId: "build", remote, kind: "unreachable" }],
			}),
		);
		vi.mocked(pinDureBackendAgain).mockClear();
		if (ends === "declined") {
			vi.mocked(askOnSshKeyCard).mockResolvedValueOnce({ state: "waiting", fingerprint: "SHA256:new" });
			vi.mocked(sshKeyCardAnswered).mockResolvedValueOnce("declined");
		} else
			vi.mocked(pinDureBackendAgain).mockResolvedValueOnce({
				kind: "refused",
				code: "backend_profiles_add_key_unavailable",
				message: "no such key file",
			});
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: "Pin again…" }));
		});

		expect(pinDureBackendAgain).toHaveBeenCalledTimes(ends === "declined" ? 0 : 1);
		expect(row("build")?.textContent).toContain(
			ends === "declined"
				? "accepted none of this computer's SSH keys"
				: "The key file this Host uses is missing",
		);
		expect(screen.getByRole("button", { name: "Pin again…" })).toBeTruthy();
	});

	it("says how to pin a refused backend of no Host in the CLI's words", async () => {
		vi.mocked(repinDureBackend).mockResolvedValueOnce({
			kind: "refused",
			code: "backend_profiles_add_ssh_failed",
			message: "run dure profiles add vm",
			serverKeyRefused: true,
		});
		show([{ profileId: "vm", remote, kind: "replaced" }]);
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: "Pin again" }));
		});
		expect(row("vm")?.textContent).toContain("isn't the one Dure trusts");
		expect(screen.getByText("run dure profiles add vm").closest("details")).not.toBeNull();
		expect(screen.getByRole("button", { name: "Pin again" })).toBeTruthy();
	});

	it("keeps ssh's own ending under Details when the server didn't answer", async () => {
		const why = "dure@gpu:22: ssh did not finish before its deadline";
		vi.mocked(checkDureBackendSetup).mockResolvedValue({
			kind: "refused",
			code: "backend_install_ssh_failed",
			message: why,
		});
		await showRead([], [], [gpu]);
		fireEvent.click(screen.getByRole("button", { name: "Set up…" }));

		const dialog = await screen.findByRole("dialog");
		expect((await within(dialog).findByText(why)).closest("details")).not.toBeNull();
		expect(dialog.textContent).toContain("Check that it's on");
	});

	it("says why the Host can't take this release, and its row keeps the reason", async () => {
		vi.mocked(checkDureBackendSetup).mockResolvedValue({
			kind: "checked",
			neededBytes: null,
			freeBytes: null,
			stopsAtLogout: false,
			refusal: {
				code: "backend_install_host_is_mac",
				message: "dure backend install sets up Linux hosts",
			},
		});
		await showRead([], [], [gpu]);

		fireEvent.click(screen.getByRole("button", { name: "Set up…" }));
		await act(async () => {});
		const refusal = "This host is a Mac. Install the Dure app there and open it: it runs its own backend.";
		expect(screen.getByRole("dialog").textContent).toContain(refusal);
		expect(
			screen.getByRole("button", { name: "Set up" }).hasAttribute("disabled"),
		).toBe(true);

		// What the host is, said plainly: no error tone and nothing to retry.
		expect(screen.getByRole("dialog").querySelector(".text-destructive")).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
		expect(hostRow("ssh-gpu")?.textContent).toContain(refusal);
		expect(hostRow("ssh-gpu")?.textContent).toContain("How to set one up");
		expect(hostRow("ssh-gpu")?.querySelector(".text-destructive")).toBeNull();
		expect(screen.queryByRole("button", { name: "Set up…" })).toBeNull();
		expect(setupDureBackend).not.toHaveBeenCalled();
	});

	it("keeps Set up again, in the error tone, for a refusal a retry can fix", async () => {
		vi.mocked(checkDureBackendSetup).mockResolvedValue({
			kind: "checked",
			neededBytes: 612_368_384,
			freeBytes: 412_090_368,
			stopsAtLogout: false,
			refusal: {
				code: "backend_install_disk_insufficient",
				message: "that host does not have room for this release",
			},
		});
		await showRead([], [], [gpu]);

		fireEvent.click(screen.getByRole("button", { name: "Set up…" }));
		await act(async () => {});
		fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
		expect(hostRow("ssh-gpu")?.querySelector(".text-destructive")).not.toBeNull();
		expect(screen.getByRole("button", { name: "Set up…" })).toBeTruthy();
	});

	it("says agents on a Host stop at logout, in the confirmation and then on its row", async () => {
		vi.mocked(checkDureBackendSetup).mockResolvedValue({
			kind: "checked",
			neededBytes: 1060481024,
			freeBytes: 137763823616,
			stopsAtLogout: true,
			refusal: null,
		});
		await showRead([], [], [gpu]);

		fireEvent.click(screen.getByRole("button", { name: "Set up…" }));
		await act(async () => {});
		expect(screen.getByRole("dialog").textContent).toContain(
			"GPU ends dure's processes at logout. Set up first asks it to keep the backend and its agents running; where only an administrator can allow that, run this there as dure:",
		);
		// The command to run next is on its own line, to copy.
		expect(
			within(screen.getByRole("dialog")).getByRole("button", { name: COPY_LINGERING }),
		).toBeTruthy();
		// The install asks the host first, so Set up goes ahead.
		expect(
			screen.getByRole("button", { name: "Set up" }).hasAttribute("disabled"),
		).toBe(false);

		fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
		expect(hostRow("ssh-gpu")?.textContent).toContain(
			"Agents on this Host stop at logout. Set up asks it to keep them running; where only an administrator can allow that, run sudo loginctl enable-linger $USER there as dure.",
		);
		// The quiet line names the command inline, and never breaks inside it.
		const inline = [...hostRow("ssh-gpu")!.querySelectorAll(".whitespace-nowrap")];
		expect(inline.map((node) => node.textContent)).toContain(
			"sudo loginctl enable-linger $USER",
		);
		expect(
			within(hostRow("ssh-gpu")!).queryByRole("button", { name: COPY_LINGERING }),
		).toBeNull();
		expect(hostRow("ssh-gpu")?.querySelector(".text-destructive")).toBeNull();
		expect(screen.getByRole("button", { name: "Set up…" })).toBeTruthy();
	});

	it("says how to let agents keep running when the host refused to, and keeps Set up again", async () => {
		vi.mocked(checkDureBackendSetup).mockResolvedValue({
			kind: "checked",
			neededBytes: 1060481024,
			freeBytes: 137763823616,
			stopsAtLogout: true,
			refusal: null,
		});
		vi.mocked(setupDureBackend).mockResolvedValue({
			kind: "refused",
			code: "backend_install_lingering_refused",
			message: "that host ends this user's processes at logout",
		});
		await showRead([], [], [gpu]);

		fireEvent.click(screen.getByRole("button", { name: "Set up…" }));
		await act(async () => {});
		fireEvent.click(screen.getByRole("button", { name: "Set up" }));
		await act(async () => {});
		const refused = hostRow("ssh-gpu");
		expect(refused?.textContent).toContain(
			"This host ends dure's processes at logout, and only an administrator can let them keep running. Run this there once as dure, then try again:",
		);
		expect(within(refused!).getByRole("button", { name: COPY_LINGERING })).toBeTruthy();
		// The refusal says it all: the row's own line about logout gives way.
		expect(refused?.textContent).not.toContain("Agents on this Host stop at logout");
		expect(refused?.querySelector(".text-destructive")).not.toBeNull();
		expect(screen.getByRole("button", { name: "Set up…" })).toBeTruthy();
	});

	it("asks on the Host's key card when this app doesn't trust its key yet, and trusts nothing itself", async () => {
		const { askOnSshKeyCard } = await import("@/lib/ssh/sshHostTrust");
		vi.mocked(askOnSshKeyCard).mockResolvedValue({
			state: "waiting",
			fingerprint: "SHA256:gpu",
		});
		vi.mocked(checkDureBackendSetup).mockResolvedValue({
			kind: "refused",
			code: "backend_profiles_add_host_key_unknown",
			message: "no key is trusted for that SSH host",
		});
		const onClose = vi.fn();
		await showRead([], [], [gpu], onClose);

		fireEvent.click(screen.getByRole("button", { name: "Set up…" }));
		await act(async () => {});
		const dialog = screen.getByRole("dialog");
		expect(dialog.textContent).toContain(
			"This app doesn't trust GPU's key yet. Connect once and accept its key, then set it up.",
		);
		expect(dialog.textContent).not.toContain("couldn't check");
		expect(dialog.querySelector(".text-destructive")).toBeNull();

		fireEvent.click(screen.getByRole("button", { name: "Connect" }));
		await act(async () => {});
		expect(askOnSshKeyCard).toHaveBeenCalledWith(gpu);
		// The card waits in front with the key's fingerprint: Settings gives way.
		expect(onClose).toHaveBeenCalled();
	});

	it("checks again when the Host's key was trusted meanwhile", async () => {
		const { askOnSshKeyCard } = await import("@/lib/ssh/sshHostTrust");
		vi.mocked(askOnSshKeyCard).mockResolvedValue({ state: "trusted" });
		vi.mocked(checkDureBackendSetup)
			.mockResolvedValueOnce({
				kind: "refused",
				code: "backend_profiles_add_host_key_unknown",
				message: "no key is trusted for that SSH host",
			})
			.mockResolvedValueOnce({
				kind: "checked",
				neededBytes: 612_368_384,
				freeBytes: 137_763_823_616,
				stopsAtLogout: false,
				refusal: null,
			});
		const onClose = vi.fn();
		await showRead([], [], [gpu], onClose);

		fireEvent.click(screen.getByRole("button", { name: "Set up…" }));
		await act(async () => {});
		fireEvent.click(screen.getByRole("button", { name: "Connect" }));
		await act(async () => {});
		expect(checkDureBackendSetup).toHaveBeenCalledTimes(2);
		expect(onClose).not.toHaveBeenCalled();
		expect(
			screen.getByRole("button", { name: "Set up" }).hasAttribute("disabled"),
		).toBe(false);
	});

	it("opens the confirmation Add Host asked for", async () => {
		vi.mocked(checkDureBackendSetup).mockReturnValue(new Promise(() => {}));
		askBackendSetup("ssh-gpu");
		await showRead([], [], [build, gpu]);

		expect(screen.getByRole("dialog").textContent).toContain(
			"Set up a Dure backend on GPU?",
		);
		expect(checkDureBackendSetup).toHaveBeenCalledWith("ssh-gpu", "gpu");
	});

	describe("removing a backend", () => {
		const PLAN: BackendRemovalPlan = {
			token: "t-1",
			refusal: null,
			continues: false,
			app: null,
			linked: [],
			stops: { agents: [], schedules: [], phones: [], teams: [] },
			removes: {
				releases: [],
				leftovers: [],
				chatRuntime: null,
				commands: ["dure"],
				service: true,
				providerSettings: [],
			},
			keeps: {
				worktrees: { uncommitted: [], unread: [] },
				data: { path: "/home/dure/.dure" },
				releases: { inUse: [], untold: [], changed: [] },
				skills: false, lingering: false, settingsCopies: [],
			},
			profilesHere: ["build"],
		};
		const NOTHING_STAYS = { inUse: [], untold: [], changed: [], misplaced: [], lingering: false, settingsCopies: [], };
		const press = async (name: string) => {
			fireEvent.click(screen.getByRole("button", { name }));
			await act(async () => {});
		};
		/** Confirms the removal of Build box's backend: `say` tells a step, and
		 * `end` how it ended. */
		async function removeIt(name = "Build box") {
			vi.mocked(readDureBackendRemovalPlan).mockResolvedValue({
				kind: "plan",
				plan: PLAN,
			});
			let say: (stage: BackendRemovalStage) => void = () => {};
			let end: (outcome: BackendRemovalOutcome) => void = () => {};
			vi.mocked(removeDureBackend).mockImplementation((_id, _token, onStage) => {
				say = onStage;
				return new Promise((resolve) => {
					end = resolve;
				});
			});
			await press("Remove backend…");
			await press(`Remove backend from ${name}`);
			expect(removeDureBackend).toHaveBeenCalledWith(
				"build",
				"t-1",
				expect.any(Function),
			);
			return {
				say: (stage: BackendRemovalStage) => act(async () => say(stage)),
				end: (outcome: BackendRemovalOutcome) => act(async () => end(outcome)),
			};
		}
		const failed = (
			changes: Partial<Extract<BackendRemovalOutcome, { kind: "failed" }>>,
		): BackendRemovalOutcome => ({
			kind: "failed",
			code: "backend_remove_stopped",
			reason: null,
			message: "the CLI's own sentence",
			step: null,
			lost: [],
			...changes,
		});

		it("says each step, and then on its Host's row what stays there and which phone hasn't heard", async () => {
			await showRead([pinned()], [linked], [build]);
			const { say, end } = await removeIt();
			expect(row("build")?.textContent).toContain("Checking that nothing changed there…");
			await say("phones");
			expect(row("build")?.textContent).toContain("Telling its phones…");
			// Nothing else acts on a backend that is going away.
			expect(within(row("build") as HTMLElement).queryByRole("button")).toBeNull();

			await end({
				kind: "done",
				keptPath: "/home/dure/.dure",
				untoldPhones: ["Pixel"],
				stays: {
					inUse: ["0.2.144"],
					untold: ["0.2.130"],
					changed: ["0.2.118"],
					misplaced: ["/home/dure/.local/share/hebbian-ide-cli/.aside.0.2.9.1"],
					lingering: true,
					settingsCopies: ["~/.codex/config.toml.before-dure-2026-12-19"],
				},
				profilesLeft: [],
			});
			catalog.read.mockResolvedValue([]);
			act(() => useBackendCompatibilityStore.setState({ backends: [] }));
			await act(async () => {});
			expect(row("build")).toBeNull();
			const said = hostRow("ssh-build")?.textContent;
			expect(said).toContain(
				"The backend is removed. Sign-ins and history are still in /home/dure/.dure there.",
			);
			expect(said).toContain("show it as unreachable until you remove it there: Pixel.");
			expect(said).toContain("Still in use there, so it stays: Dure 0.2.144.");
			expect(said).toContain("Your settings as they were before Dure changed them are still there: ~/.codex/config.toml.before-dure-2026-12-19.");
			expect(said).toContain("(lingering is on). To turn that off, run this on the server:loginctl disable-linger");
			expect(said).toContain("Dure can't tell whether something there still uses it, so it stays: Dure 0.2.130.");
			expect(said).toContain("Changed since Dure installed it, so it stays: Dure 0.2.118.");
			expect(said).toContain("once that has ended: /home/dure/.local/share/hebbian-ide-cli/.aside.0.2.9.1.");
		});

		it("names both ways out of one that stopped halfway: go on, or the commands that bring the backend back", async () => {
			await showRead([pinned()], [linked], [build]);
			const { end } = await removeIt();
			await end(
				failed({
					step: "phones",
					lost: [
						{ what: "service", command: "dure backend update build", there: false },
						{ what: "settings", command: "dure integration install --global --approve-global-config", there: true },
						{ what: "phones", command: null, there: false },
					],
				}),
			);
			const said = row("build")?.textContent;
			expect(said).toContain("Stopped halfway. The backend may still be running.");
			expect(said).toContain("Run this on this computer:dure backend update build");
			expect(said).toContain(
				"Run this on the server:dure integration install --global --approve-global-config",
			);
			expect(said).toContain("Pair them again.");
			expect(said).toContain("the CLI's own sentence");
			await press("Continue removing…");
			expect(readDureBackendRemovalPlan).toHaveBeenCalledTimes(2);
		});

		it("leaves the row as it was when nothing was removed, and says why until the next try", async () => {
			await showRead([pinned()], [linked], [build]);
			const { end } = await removeIt();
			await end(
				failed({
					code: "backend_remove_refused",
					reason: "backend_remove_older_in_way",
				}),
			);
			expect(row("build")?.textContent).toContain(
				"An older backend is still in the way there, so nothing was removed.",
			);
			expect(row("build")?.textContent).toContain("dure backend previous");
			expect(row("build")?.textContent).toContain("Up to date");
			await press("Remove backend…");
			expect(row("build")?.textContent).not.toContain("An older backend");
		});

		it("says it on a row of its own for a backend that served no Host", async () => {
			await showRead([], [linked], []);
			const { end } = await removeIt("build");
			await end({ kind: "done", keptPath: null, untoldPhones: [], stays: NOTHING_STAYS, profilesLeft: [] });
			act(() => useBackendCompatibilityStore.setState({ backends: [] }));
			expect(
				document.querySelector('[data-backend-removed="build"]')?.textContent,
			).toContain("Sign-ins and history are still in ~/.dure there.");
			expect(screen.queryByText("No SSH backends")).toBeNull();
			// Settings keeps the page for it, though nothing else is on it.
			const shown = renderHook(() => useBackendsPageShown());
			expect(shown.result.current).toBe(true);
			act(() => useBackendRemovalStore.setState({ runs: {} }));
			expect(shown.result.current).toBe(false);
		});

		const address = ({ host, port, user }: SshHostConfig) => ({ host, port, user });
		async function reassignToGpu(kind: "current" | "gone") {
			const remote = address(gpu);
			catalog.read.mockResolvedValue([
				testDureBackendProfile("build", "ssh", {
					target: { source: "ssh", hostId: "build", appHostId: gpu.id, remote },
				}),
			]);
			await act(async () => {
				useBackendCompatibilityStore.setState({
					backends: [kind === "current" ? { ...linked, remote } : { profileId: "build", kind, remote }],
				});
			});
		}

		it("shows the new server when a profile is reassigned during removal", async () => {
			await showRead([pinned()], [{ ...linked, remote: address(build) }], [build, gpu]);
			const { end } = await removeIt();
			await end({
				kind: "done",
				keptPath: null,
				untoldPhones: [],
				stays: NOTHING_STAYS,
				profilesLeft: ["build"],
			});
			await reassignToGpu("current");
			const said = row("build")?.textContent;
			expect(said).toContain("GPU");
			expect(said).not.toContain("The backend is removed");
			expect(said).not.toContain("still has the backend profile");
			expect(said).toContain("Up to date");
			const actions = within(row("build")!);
			expect(actions.queryByRole("button", { name: "Forget it on this computer…" })).toBeNull();
			expect(actions.getByRole("button", { name: "Remove backend…" })).toBeTruthy();
			expect(hostRow("ssh-build")?.textContent).toContain("The backend is removed");
		});

		it("does not offer to continue another server's removal on the new Host's row", async () => {
			await showRead([pinned()], [{ ...linked, remote: address(build) }], [build, gpu]);
			const { end } = await removeIt();
			await end(failed({ step: "files", reason: "backend_remove_files_left" }));
			await reassignToGpu("gone");
			const actions = within(hostRow("ssh-gpu")!);
			expect(actions.queryByRole("button", { name: "Continue removing…" })).toBeNull();
			expect(actions.getByRole("button", { name: "Set up…" })).toBeTruthy();
		});

		it("offers to forget a profile that its removal couldn't take out, and says when that fails too", async () => {
			await showRead([pinned()], [linked], [build]);
			const { end } = await removeIt();
			await end({
				kind: "done",
				keptPath: "/home/dure/.dure",
				untoldPhones: [],
				stays: NOTHING_STAYS,
				profilesLeft: ["build"],
			});
			expect(row("build")?.textContent).toContain(
				"This computer still has the backend profile build.",
			);
			vi.mocked(removeDureBackendProfile).mockResolvedValueOnce({
				kind: "refused",
				code: "backend_profiles_write_failed",
				message: "the disk is full",
			});
			await press("Forget it on this computer…");
			await press("Forget it");
			expect(row("build")?.textContent).toContain(
				"This computer couldn't forget it, and nothing was changed.",
			);
			expect(row("build")?.textContent).toContain("the disk is full");

			await press("Forget it on this computer…");
			await press("Forget it");
			const said = row("build")?.textContent;
			expect(said).not.toContain("couldn't forget it");
			expect(said).not.toContain("still has the backend profile");
			// What stays on the server is still said.
			expect(said).toContain("Sign-ins and history are still in /home/dure/.dure there.");
		});

		it("offers both for one that can't be reached, and only to forget one that is gone", async () => {
			await showRead([pinned()], [{ profileId: "build", remote, kind: "unreachable" }], [build]);
			const names = () =>
				Array.from(
					(row("build") ?? hostRow("ssh-build"))?.querySelectorAll("[data-leave]") ?? [],
					(element) => element.getAttribute("data-leave"),
				);
			expect(names()).toEqual(["remove", "forget"]);
			await press("Forget it on this computer…");
			await press("Forget it");
			expect(removeDureBackendProfile).toHaveBeenCalledExactlyOnceWith("build");
			cleanup();
			await showRead([pinned()], [{ profileId: "build", remote, kind: "gone" }], [build]);
			expect(names()).toEqual(["forget"]);
		});

		const stopped = (changes = {}) =>
			failed({
				step: "service",
				lost: [
					{ what: "settings", command: "dure integration install", there: true },
				],
				...changes,
			});

		it("shows an update's own words after a removal that stopped, and what the backend still lacks", async () => {
			await showRead([pinned()], [{ ...linked, kind: "behind", version: "0.2.110" } as BackendStatus], [build]);
			const { end } = await removeIt();
			await end(stopped());
			vi.mocked(readDureBackendRemovalPlan).mockResolvedValue({
				kind: "plan",
				plan: { ...PLAN, token: null, refusal: { code: "backend_remove_backend_silent", message: "silent" } },
			});
			await press("Continue removing…");
			vi.mocked(updateDureBackend).mockResolvedValue({
				kind: "refused",
				code: "backend_install_lingering_refused",
				message: "the install's own sentence",
			});
			fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Update" }));
			await act(async () => {});
			const said = () => row("build")?.textContent;
			expect(said()).toContain("the install's own sentence");
			expect(said()).not.toContain("Stopped halfway");
			// The backend goes on, so it can be removed or kept like any other.
			expect(said()).toContain("Remove backend…");
			expect(said()).toContain("An earlier removal of this backend stopped halfway.");
			expect(said()).toContain("dure integration install");
			await press("Hide this");
			expect(said()).not.toContain("dure integration install");
		});

		it("keeps an update's progress in sight while the backend can't be reached", async () => {
			vi.mocked(updateDureBackend).mockReturnValue(new Promise(() => {}));
			const behind = { ...linked, kind: "behind", version: "0.2.110" } as BackendStatus;
			await showRead([pinned()], [behind], [build]);
			await press("Update");
			act(() =>
				useBackendCompatibilityStore.setState({
					backends: [{ profileId: "build", remote, kind: "unreachable" }],
				}),
			);
			expect(row("build")?.textContent).toContain("Updating…");
			expect(row("build")?.textContent).not.toContain("Try again");
		});

		it("goes on from a Host's row when the command is gone there and the files aren't", async () => {
			await showRead([pinned()], [linked], [build]);
			const { end } = await removeIt();
			await end(stopped({ step: "files", reason: "backend_remove_files_left", lost: [] }));
			act(() =>
				useBackendCompatibilityStore.setState({
					backends: [{ profileId: "build", remote, kind: "gone" }],
				}),
			);
			const said = () => hostRow("ssh-build")?.textContent;
			expect(said()).toContain("some of its files are still there");
			expect(said()).not.toContain("Set up…");
			await press("Continue removing…");
			expect(screen.getByRole("dialog").textContent).toContain(
				"Remove the Dure backend from Build box?",
			);
		});

		it("says what the person was shown once the server has finished by itself", async () => {
			await showRead([pinned()], [linked], [build]);
			const { end } = await removeIt();
			await end(stopped({ step: "files", lost: [] }));
			expect(row("build")?.textContent).toContain("The server may still finish that by itself");
			// Nothing has failed yet, and going on is for one that stopped.
			expect(row("build")?.querySelector(".text-destructive")).toBeNull();
			expect(screen.queryByRole("button", { name: "Continue removing…" })).toBeNull();
			vi.mocked(readDureBackendRemovalPlan).mockReturnValue(new Promise(() => {}));
			await press("Look again");
			expect(readDureBackendRemovalPlan).toHaveBeenCalledTimes(2);
			expect(
				screen.getByRole("button", { name: "Look again" }).getAttribute("aria-busy"),
			).toBe("true");
			act(() =>
				useBackendCompatibilityStore.setState({
					backends: [{ profileId: "build", remote, kind: "gone" }],
				}),
			);
			expect(hostRow("ssh-build")?.textContent).toContain(
				"Sign-ins and history are still in /home/dure/.dure there.",
			);
		});

		it.each([
			["one that can have another", build],
			["one that signs in with a password", { ...build, auth: "password" }],
		] as const)("asks to forget, from removing its Host, %s, a backend that nobody can look at any more", async (_host, host) => {
			askBackendRemoval("ssh-build");
			await showRead([pinned()], [{ profileId: "build", remote, kind: "gone" }], [host]);
			expect(screen.getByRole("dialog").textContent).toContain(
				"Forget the backend on Build box here?",
			);
		});

		it("opens the question that removing its Host offers first", async () => {
			vi.mocked(readDureBackendRemovalPlan).mockReturnValue(new Promise(() => {}));
			askBackendRemoval("ssh-build");
			await showRead([pinned()], [linked], [build]);
			expect(screen.getByRole("dialog").textContent).toContain(
				"Remove the Dure backend from Build box?",
			);
			expect(readDureBackendRemovalPlan).toHaveBeenCalledExactlyOnceWith("build");
		});
	});

	it("offers Set up in the Windows app, and to edit a Host that follows an SSH config alias", async () => {
		setDesktopPlatform("windows");
		const alias: SshHostConfig = { ...build, sshConfigAlias: "build", followsSshConfig: true };
		await showRead([], [], [gpu, alias]);
		expect(hostRow("ssh-gpu")?.textContent).toContain("Set up");
		expect(hostRow("ssh-build")?.textContent).toContain("Follows an SSH config alias");
		expect(buttonsOf("ssh-build")).toEqual(["Edit host"]);

		fireEvent.click(screen.getByRole("button", { name: "Edit host" }));
		const dialog = within(screen.getByRole("dialog"));
		expect(dialog.getByText("Edit SSH Host")).toBeTruthy();
		expect(dialog.getByDisplayValue("Build box")).toBeTruthy();
	});

	describe("a server's ID that this app hasn't pinned (#3460)", () => {
		const servers: BackendStatus[] = [
			{ profileId: "lab", remote, kind: "current", version: "0.2.117" },
			{ profileId: "gpu-box", remote, kind: "current", version: "0.2.117" },
		];
		const notice = {
			profileId: "lab",
			said: { account: "a" },
			news: "id",
			sharedWith: null,
		} as const;
		const line = (profileId: string) => row(profileId)?.querySelector("[data-server-id]");

		it("counts once the person confirms it in the server's row", async () => {
			ids.notices.mockResolvedValueOnce([notice]).mockResolvedValueOnce([]);
			show(servers);
			const confirm = await screen.findByRole("button", { name: "Confirm server: lab" });
			expect(line("lab")?.textContent).toContain("This server reports a new ID");
			expect(line("gpu-box")).toBeNull();
			await act(async () => fireEvent.click(confirm));
			expect(ids.confirm).toHaveBeenCalledWith(notice);
			expect(line("lab")).toBeNull();
		});

		it("says what is new about the server", async () => {
			ids.notices.mockResolvedValueOnce([
				{ ...notice, news: "first" },
				{ ...notice, profileId: "gpu-box", news: "account" },
			]);
			show(servers);
			await screen.findByRole("button", { name: "Confirm server: lab" });
			expect(line("lab")?.textContent).toContain("hasn't confirmed this server's ID yet");
			expect(line("gpu-box")?.textContent).toContain("sign-in or host key changed");
		});

		it("can't be confirmed while another server reports the same one", async () => {
			ids.notices.mockResolvedValueOnce([
				{ ...notice, sharedWith: "gpu-box" },
				{ ...notice, profileId: "gpu-box", sharedWith: "lab" },
			]);
			show(servers);
			await screen.findByText(/reports the same ID/, { selector: '[data-backend-row="lab"] span' });
			expect(line("lab")?.textContent).toContain("gpu-box reports the same ID");
			expect(line("gpu-box")?.textContent).toContain("lab reports the same ID");
			expect(screen.queryByRole("button", { name: /Confirm server/ })).toBeNull();
		});
	});
});

// @vitest-environment jsdom

import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import { t } from "@/lib/i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Project, SshHostConfig } from "@/types";

const mocks = vi.hoisted(() => ({
	writeText: vi.fn(),
	executeRemoval: vi.fn(),
	openTerminal: vi.fn(),
	confirm: vi.fn(),
	message: vi.fn(),
	open: vi.fn(),
	openGitPanel: vi.fn(),
	listProviderConversations: vi.fn(),
	addLocalProject: vi.fn(),
	invoke: vi.fn(),
}));

vi.mock("@/lib/agents/resourceLifecycle", async (original) => ({
	...(await original<typeof import("@/lib/agents/resourceLifecycle")>()),
	executeProjectRemoval: mocks.executeRemoval,
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: mocks.writeText }));
vi.mock("@/lib/workspace/dock/terminalOpen", () => ({ openTerminalOnDesktop: mocks.openTerminal }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/plugin-dialog", () => ({
	confirm: mocks.confirm,
	message: mocks.message,
	open: mocks.open,
}));
vi.mock("@/lib/workspace/dock/openScmPanel", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/workspace/dock/openScmPanel")
	>()),
	openGitPanel: mocks.openGitPanel,
}));
vi.mock("@/lib/agents/providerConversationDiscovery", () => ({
	listProviderConversations: mocks.listProviderConversations,
}));

import { LocationManagerDialog } from "@/components/spaces/LocationManagerDialog";
import { BriefToasts } from "@/components/Toaster";
import { onOpenSettings } from "@/lib/settings/settingsBus";
import { useStore } from "@/store";
import { setDesktopPlatform } from "@/test/desktopPlatform";

const projects: Project[] = [
	{
		id: "project-local",
		name: "Hebbian",
		path: "/work/hebbian",
		kind: "local",
		isRepo: true,
	},
	{
		id: "project-remote",
		name: "runtime",
		path: "/srv/runtime",
		kind: "ssh",
		sshHostId: "host-pixel",
		isRepo: false,
	},
];

const hosts: SshHostConfig[] = [
	{
		id: "host-pixel",
		name: "pixel",
		host: "pixel.example.com",
		port: 22,
		user: "dev",
		auth: "auto",
	},
];

describe("LocationManagerDialog", () => {
	it("searches this computer beyond session history and registers a result", async () => {
		mocks.listProviderConversations.mockResolvedValue([]);
		mocks.invoke.mockImplementation(async (command: string) => {
			if (command === "search_local_directories") return ["/work/unseen"];
			if (command === "locate_git_checkout_paths") return [{ schemaVersion: 1, canonicalPath: "/work/unseen", gitCommonDir: "/work/unseen/.git" }];
			return undefined;
		});
		useStore.setState({ addLocalProject: mocks.addLocalProject } as never);
		render(<LocationManagerDialog open onOpenChange={vi.fn()} />);
		fireEvent.change(screen.getByPlaceholderText(t("spaces.locations.searchPlaceholder")), { target: { value: "unseen" } });
		const result = await screen.findByText("/work/unseen");
		fireEvent.click(result);
		await waitFor(() => expect(mocks.addLocalProject).toHaveBeenCalledWith("/work/unseen"));
	});

	it("names the computer it connects to on Windows, whole, and does so on Enter", async () => {
		setDesktopPlatform("windows");
		mocks.invoke.mockImplementation(async (command: string) =>
			command === "search_local_directories" ? [] : undefined);
		render(<LocationManagerDialog open onOpenChange={vi.fn()} />);
		const field = screen.getByPlaceholderText(t("spaces.locations.searchPlaceholder"));
		fireEvent.change(field, { target: { value: "\\\\files.example.com\\team" } });
		const name = screen.getByText(/^\W?files\.example\.com\W?$/);
		expect(name.parentElement?.textContent).toBe(
			t("spaces.locations.searchServerHint", { server: "files.example.com" }),
		);
		fireEvent.keyDown(field, { key: "Enter" });
		await waitFor(() => expect(mocks.invoke).toHaveBeenCalledWith(
			"search_local_directories", expect.anything(),
		));
		expect(name.isConnected).toBe(false);
	});

	beforeEach(() => {
		vi.clearAllMocks();
		mocks.invoke.mockReset();
		mocks.invoke.mockImplementation(async (command: string) => {
			if (command === "dure_backend_profiles") return { schemaVersion: 1, profiles: [] };
			if (command === "kept_values") return { removed: 0, left: 0 };
		});
		mocks.confirm.mockResolvedValue(false);
		mocks.executeRemoval.mockResolvedValue(undefined);
		mocks.listProviderConversations.mockResolvedValue([]);
		useStore.setState({
			projects,
			sshHosts: hosts,
			pinnedProjects: ["project-remote"],
			agents: [],
			activeSpaceId: "desktop-main",
		});
	});

	afterEach(cleanup);

	it("opens a local folder in a terminal without offering provider shortcuts", () => {
		render(<LocationManagerDialog open onOpenChange={vi.fn()} />);
		const location = within(document.querySelector<HTMLElement>('[data-location-id="project-local"]')!);
		expect(location.queryByRole("button", { name: /Claude|Codex/ })).toBeNull();
		expect(location.queryByRole("button", { expanded: false })).toBeNull();
		fireEvent.click(location.getByRole("button", { name: t("common.openTerminal") }));
		expect(mocks.openTerminal).toHaveBeenCalledWith("desktop-main", {
			kind: "local", cwd: "/work/hebbian",
		});
	});

	it("opens a terminal on the selected host and exposes project info and copy path without panes", async () => {
		render(<LocationManagerDialog open onOpenChange={vi.fn()} />);
		const location = within(document.querySelector<HTMLElement>('[data-location-id="project-remote"]')!);
		expect(location.queryByRole("button", { name: /Claude|Codex/ })).toBeNull();
		expect(location.queryByRole("button", { expanded: false })).toBeNull();
		fireEvent.click(location.getByRole("button", { name: t("common.openTerminal") }));
		expect(mocks.openTerminal).toHaveBeenCalledWith("desktop-main", expect.objectContaining({
			kind: "ssh", hostId: "host-pixel", cwd: "/srv/runtime",
		}));
		fireEvent.click(location.getByRole("button", { name: t("spaces.projectInfo.title") }));
		mocks.writeText.mockResolvedValueOnce(undefined);
		fireEvent.click(await screen.findByRole("button", { name: t("spaces.projectInfo.copyPath") }));
		expect(mocks.writeText).toHaveBeenCalledExactlyOnceWith("/srv/runtime");
		expect(await screen.findByText(t("common.copiedToClipboard"))).toBeTruthy();
		mocks.writeText.mockRejectedValueOnce(new Error("clipboard unavailable"));
		fireEvent.click(screen.getByRole("button", { name: t("spaces.projectInfo.copyPath") }));
		expect(await screen.findByText(t("common.copyToClipboardFailed"))).toBeTruthy();
	});

	it("unpins and confirms removal of the chosen location without a pane", async () => {
		render(<LocationManagerDialog open onOpenChange={vi.fn()} />);
		const location = within(document.querySelector<HTMLElement>('[data-location-id="project-remote"]')!);
		fireEvent.click(location.getByRole("button", { name: t("spaces.locations.unpin") }));
		expect(useStore.getState().pinnedProjects).toEqual([]);
		fireEvent.click(location.getByRole("button", { name: t("spaces.locations.remove") }));
		expect(mocks.executeRemoval).not.toHaveBeenCalled();
		const confirm = await location.findByRole("alertdialog");
		fireEvent.click(within(confirm).getByRole("button", { name: t("spaces.locations.remove") }));
		await waitFor(() => expect(mocks.executeRemoval).toHaveBeenCalledExactlyOnceWith(
			expect.objectContaining({projectId: "project-remote", agents: []}),
		));
	});

	it("says before an immediate confirm that kept passwords and keys may go, for the selected computer", () => {
		render(<LocationManagerDialog open onOpenChange={vi.fn()} />);
		const remove = (id: string) => {
			const location = within(document.querySelector<HTMLElement>(`[data-location-id="${id}"]`)!);
			fireEvent.click(location.getByRole("button", { name: t("spaces.locations.remove") }));
			return within(location.getByRole("alertdialog"));
		};
		// Nothing is awaited: the words are there as soon as the button is.
		const local = remove("project-local");
		expect(local.getByText(new RegExp(t("spaces.locations.removeForgetsKept")))).toBeTruthy();
		fireEvent.click(local.getByRole("button", { name: t("spaces.locations.remove") }));
		expect(mocks.executeRemoval).toHaveBeenCalledOnce();
		expect(mocks.invoke).not.toHaveBeenCalledWith("kept_values", expect.anything());
		cleanup();
		render(<LocationManagerDialog open onOpenChange={vi.fn()} />);
		const server = remove("project-remote");
		expect(server.queryByText(new RegExp(t("spaces.locations.removeForgetsKept")))).toBeNull();
		expect(server.getByText(new RegExp(t("spaces.locations.removeServerKept")))).toBeTruthy();
	});

	it.each(["project-local", "project-remote"])("says what may be left once %s is removed, with a way to it", async (id) => {
		mocks.invoke.mockImplementation(async (command: string) => {
			if (command === "dure_backend_profiles") return { schemaVersion: 1, profiles: [] };
			if (command === "kept_values") throw { code: "team_hosting_failed", because: "kept_store" };
		});
		const asked = vi.fn();
		const stop = onOpenSettings(asked);
		const close = vi.fn();
		render(<><LocationManagerDialog open onOpenChange={close} /><BriefToasts className="" /></>);
		const location = within(document.querySelector<HTMLElement>(`[data-location-id="${id}"]`)!);
		fireEvent.click(location.getByRole("button", { name: t("spaces.locations.remove") }));
		fireEvent.click(within(location.getByRole("alertdialog")).getByRole("button", { name: t("spaces.locations.remove") }));
		expect(await screen.findByText(id === "project-local" ? t("spaces.locations.removeKeptLeft")
			: t("spaces.locations.serverKeptLeft", { server: hosts[0].name, page: t("settings.nav.privacy") }))).toBeTruthy();
		expect(mocks.message).not.toHaveBeenCalled();
		fireEvent.click(screen.getByText(t("common.openSettings")));
		expect(close).toHaveBeenCalledWith(false);
		expect(asked.mock.calls[0][0]).toBe("privacy");
		expect(mocks.executeRemoval).toHaveBeenCalledOnce();
		stop();
	});

	it("never offers a local launch for a folder on a missing server", () => {
		useStore.setState({sshHosts: []});
		render(<LocationManagerDialog open onOpenChange={vi.fn()} />);
		const location = within(document.querySelector<HTMLElement>('[data-location-id="project-remote"]')!);
		expect(location.queryByRole("button",{name:t("common.openTerminal")})).toBeNull();
		expect(location.getByRole("button",{name:t("spaces.projectInfo.title")})).toBeTruthy();
	});

	it("manages registered locations without making Project a top-level tab", async () => {
		render(<LocationManagerDialog open onOpenChange={vi.fn()} />);

		expect(screen.getByRole("heading", { name: t("spaces.locations.manage") })).toBeTruthy();
		expect(screen.getByText("/work/hebbian")).toBeTruthy();
		expect(screen.getByText("/srv/runtime")).toBeTruthy();

		fireEvent.change(
			screen.getByPlaceholderText(t("spaces.locations.searchPlaceholder")),
			{
				target: { value: "pixel" },
			},
		);
		expect(screen.getByText("runtime")).toBeTruthy();
		expect(screen.queryByText("Hebbian")).toBeNull();

		fireEvent.change(
			screen.getByPlaceholderText(t("spaces.locations.searchPlaceholder")),
			{
				target: { value: "" },
			},
		);
		const remoteRow = document.querySelector(
			'[data-location-id="project-remote"]',
		);
		const localRow = document.querySelector(
			'[data-location-id="project-local"]',
		);
		expect(remoteRow).toBeTruthy();
		expect(localRow).toBeTruthy();
		const dataTransfer = { effectAllowed: "none" };
		fireEvent.dragStart(remoteRow as Element, { dataTransfer });
		fireEvent.dragOver(localRow as Element, { dataTransfer });
		fireEvent.drop(localRow as Element, { dataTransfer });
		expect(useStore.getState().projects.map((project) => project.id)).toEqual([
			"project-remote",
			"project-local",
		]);

		fireEvent.click(screen.getByRole("button", { name: "상단 고정" }));
		expect(useStore.getState().pinnedProjects).toContain("project-local");

		fireEvent.click(screen.getByRole("button", { name: t("common.sourceControl") }));
		expect(mocks.openGitPanel).toHaveBeenCalledWith(
			"desktop-main",
			expect.objectContaining({ id: "project-local", name: "Hebbian" }),
		);

		fireEvent.click(
			screen.getAllByRole("button", { name: t("spaces.locations.remove") })[0],
		);
		// 확인은 그 자리에서(SOUL §6): 팝업 대신 행이 인라인 확인 행으로 바뀐다.
		const confirmRow = await screen.findByRole("alertdialog");
		expect(mocks.confirm).not.toHaveBeenCalled();
		expect(confirmRow.getAttribute("aria-label")).toContain("runtime");
		fireEvent.click(
			within(confirmRow).getByRole("button", { name: t("common.cancel") }),
		);
		expect(screen.queryByRole("alertdialog")).toBeNull();
		expect(useStore.getState().projects).toHaveLength(2);
	});

	it("offers folders the machine already worked in when nothing matches yet", async () => {
		mocks.listProviderConversations.mockResolvedValue([
			// 이미 등록된 위치는 다시 권하지 않는다.
			{ provider: "codex", id: "a", cwd: "/work/hebbian", title: "x", mtime: 90, resumeCapability: "exact", executionLocation: "local" },
			{ provider: "codex", id: "b", cwd: "/work/atlas/sub", repositoryRoot: "/work/atlas", title: "y", mtime: 50, resumeCapability: "exact", executionLocation: "local" },
			{ provider: "claude", id: "c", cwd: "/work/atlas", title: "z", mtime: 70, resumeCapability: "exact", executionLocation: "local" },
		]);
		useStore.setState({ addLocalProject: mocks.addLocalProject } as never);
		render(<LocationManagerDialog open onOpenChange={vi.fn()} />);

		await screen.findByText("/work/atlas");
		// 두 대화가 같은 저장소를 가리키므로 한 줄로 합쳐진다.
		expect(screen.getByText("세션 2개")).toBeTruthy();
		expect(document.querySelectorAll("[data-location-suggestion]")).toHaveLength(1);

		// 등록된 위치가 없어도 검색이 이 목록을 좁힌다 — 사용자가 겪은 "검색이
		// 아무 일도 안 한다"가 여기서 끊긴다.
		fireEvent.change(screen.getByPlaceholderText(t("spaces.locations.searchPlaceholder")), {
			target: { value: "없는폴더" },
		});
		expect(document.querySelectorAll("[data-location-suggestion]")).toHaveLength(0);
		fireEvent.change(screen.getByPlaceholderText(t("spaces.locations.searchPlaceholder")), {
			target: { value: "atlas" },
		});
		expect(document.querySelectorAll("[data-location-suggestion]")).toHaveLength(1);

		fireEvent.click(
			document.querySelector('[data-location-suggestion="/work/atlas"]') as Element,
		);
		await waitFor(() =>
			expect(mocks.addLocalProject).toHaveBeenCalledWith("/work/atlas"),
		);
	});
});

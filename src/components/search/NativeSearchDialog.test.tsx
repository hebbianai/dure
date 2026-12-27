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

const mocks = vi.hoisted(() => ({
	navigateToPanel: vi.fn(),
	writeText: vi.fn(),
	runShell: vi.fn(),
	requestFeedback: vi.fn(),
	runAppCommand: vi.fn(),
	readAppCommandContext: vi.fn(),
	pluginsEnabled: [] as string[],
	panels: [] as Array<{
		id: string;
		params: Record<string, unknown>;
		api: { component: string; getParameters(): unknown };
	}>,
}));

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
	writeText: mocks.writeText,
}));
vi.mock("@/lib/workspace/dock/openScmPanel", () => ({
	openGitPanel: vi.fn(),
}));
vi.mock("@/lib/workspace/dock", () => ({
	openAgentPanelOnDesktop: vi.fn(),
	withDesktopDockview: vi.fn(),
}));
vi.mock("@/lib/workspace/dock/terminalOpen", () => ({
	openTerminal: vi.fn(),
}));
vi.mock("@/lib/workspace/dock/dockRegistry", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/workspace/dock/dockRegistry")>()),
	mountedDockviewEntries: () => [["desk-1", { panels: mocks.panels }]],
}));
vi.mock("@/lib/workspace/dock/panelFocusHandoff", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/workspace/dock/panelFocusHandoff")>()),
	navigateToPanel: mocks.navigateToPanel,
}));
vi.mock("@/lib/files/fileViewerPane", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/files/fileViewerPane")>()),
	openFileViewer: vi.fn(),
}));
vi.mock("@/lib/ipc/process", () => ({
	runShell: mocks.runShell,
}));
vi.mock("@/lib/ipc", () => ({
	hostToOpts: vi.fn(),
	sshExecOnce: vi.fn(),
}));
vi.mock("@/lib/feedback/feedbackActivation", () => ({
	requestFeedback: mocks.requestFeedback,
}));

// GitHub's view and Beads', from the catalog; which plugins are on, from
// the permission store. The gate between them is the rail's, unmocked.
vi.mock("@/components/plugins/usePluginViewCatalog", () => {
	const view = (pluginId: string, title: string) => ({
		plugin: { manifest: { id: pluginId } },
		contributionId: `${pluginId}.views`,
		container: { id: `${pluginId}.work`, title: { default: title }, icon: "list_todo" },
		views: [],
	});
	const containers = [view("dure.github", "GitHub"), view("dure.beads", "Beads")];
	return { usePluginViewCatalog: () => ({ containers }) };
});
vi.mock("@/lib/plugins/usePluginPermissionWorkspace", () => ({
	usePluginsEnabled: (pluginIds: readonly string[]) =>
		new Set(pluginIds.filter((id) => mocks.pluginsEnabled.includes(id))),
}));

vi.mock("@/lib/commands/appCommandRunner", () => ({
	readAppCommandContext: mocks.readAppCommandContext,
	runAppCommand: mocks.runAppCommand,
}));

import { NativeSearchDialog } from "@/components/search/NativeSearchDialog";
import { t } from "@/lib/i18n";
import { resolveShortcuts } from "@/lib/settings/shortcutBindings";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useStore } from "@/store";

/** Matches an accessible name that contains this text literally. */
function containing(text: string): RegExp {
	return new RegExp(text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
}

describe("NativeSearchDialog", () => {
	beforeEach(async () => {
		vi.clearAllMocks();
		mocks.pluginsEnabled = [];
		const actual = await vi.importActual<
			typeof import("@/lib/commands/appCommandRunner")
		>("@/lib/commands/appCommandRunner");
		mocks.readAppCommandContext.mockImplementation(actual.readAppCommandContext);
		mocks.runAppCommand.mockImplementation(actual.runAppCommand);
		mocks.panels = [
			{
				id: "agent:alpha",
				params: { agentRef: { agentId: "alpha" } },
				api: { component: "agent", getParameters: () => ({}) },
			},
			{
				id: "pane-beta",
				params: { agentRef: { agentId: "beta" } },
				api: { component: "agent", getParameters: () => ({}) },
			},
		];
		mocks.runShell.mockResolvedValue({ stdout: "", stderr: "", code: 0 });
		mocks.writeText.mockResolvedValue(undefined);
		useAgentAttention.setState({ displayStates: {} });
		useStore.setState({
			activeSpaceId: "desk-1",
			spaces: [{ id: "desk-1", name: "Main" }],
			layouts: {},
			projects: [
				{
					id: "project-1",
					name: "Dure",
					path: "/repo",
					kind: "local",
					isRepo: true,
				},
			],
			agents: [
				{
					id: "alpha",
					name: "Alpha",
					provider: "codex",
					projectId: "project-1",
					worktreePath: "/repo/.worktrees/alpha",
					branch: "alpha",
					sessionId: "alpha-session",
					sessionKind: "pty",
				},
				{
					id: "beta",
					name: "Beta",
					provider: "claude",
					projectId: "project-1",
					worktreePath: "/repo/.worktrees/beta",
					branch: "beta",
					sessionId: "beta-session",
					sessionKind: "pty",
				},
			],
			sshHosts: [],
			agentActivity: { alpha: "working", beta: "waiting" },
			sessionAgentRuntimeState: {},
			sessionCwd: {},
			sessionAgent: {},
			sessionTitle: {},
			sessionActivity: {},
		});
	});

	afterEach(() => cleanup());

	it("opens from a preserved request, scopes agents, and focuses the selected pane", async () => {
		render(
			<NativeSearchDialog request={{ revision: 1, initialQuery: "" }} />,
		);

		const input = await screen.findByRole("combobox");
		fireEvent.change(input, { target: { value: "@ beta" } });
		expect(await screen.findByText("Beta")).toBeTruthy();
		fireEvent.keyDown(input, { key: "Enter" });

		expect(mocks.navigateToPanel).toHaveBeenCalledWith("desk-1", "pane-beta");
	});

	it("searches shell history and copies a command instead of executing it", async () => {
		mocks.runShell.mockResolvedValue({
			stdout: ": 1720000000:0;git status\n",
			stderr: "",
			code: 0,
		});
		render(
			<NativeSearchDialog request={{ revision: 1, initialQuery: "" }} />,
		);

		const input = await screen.findByRole("combobox");
		fireEvent.change(input, { target: { value: "> git status" } });
		await waitFor(() => expect(screen.getByText("git status")).toBeTruthy());
		expect(screen.getByText("Enter 복사")).toBeTruthy();
		fireEvent.keyDown(input, { key: "Enter" });

		await waitFor(() =>
			expect(mocks.writeText).toHaveBeenCalledWith("git status"),
		);
		expect(mocks.navigateToPanel).not.toHaveBeenCalled();
	});

	it("only activates feedback once this palette is actually gone, not after a fixed delay", async () => {
		render(<NativeSearchDialog request={{ revision: 1, initialQuery: "" }} />);

		// requestFeedback() itself reports whether the palette was still in the
		// DOM at the moment it fired — pinning the ordering to that fact, not
		// to any particular number of frames or a timer.
		const paletteStillPresentWhenCalled: boolean[] = [];
		mocks.requestFeedback.mockImplementation(() => {
			paletteStillPresentWhenCalled.push(screen.queryByRole("dialog") !== null);
		});

		const input = await screen.findByRole("combobox");
		expect(screen.getByRole("dialog")).toBeTruthy();
		fireEvent.change(input, { target: { value: "> feedback" } });
		await waitFor(() => expect(mocks.requestFeedback).not.toHaveBeenCalled());
		fireEvent.keyDown(input, { key: "Enter" });

		// The dialog starts closing synchronously (setOpen(false) inside
		// execute()), but requestFeedback() must not fire until Radix's own
		// onCloseAutoFocus says the close finished — not merely after this
		// dialog's onOpenChange or a microtask.
		await waitFor(() => expect(mocks.requestFeedback).toHaveBeenCalledTimes(1));
		expect(paletteStillPresentWhenCalled).toEqual([false]);
		expect(screen.queryByRole("dialog")).toBeNull();
	});

	describe("app commands", () => {
		const EVERYTHING = {
			spaces: [
				{ id: "desk-1", name: "Main" },
				{ id: "desk-2", name: "planner" },
				{ id: "desk-3", name: "api-server" },
			],
			activeSpaceId: "desk-1",
			hasActivePane: true,
			canBalancePanes: true,
			canUndoPaneMove: true,
			hasNextUp: true,
			devBuild: true,
			proInterface: true,
			views: [],
			shownView: null,
			sshHosts: [],
		};

		it("shows every shortcut on the Shortcuts page with its keys", async () => {
			mocks.readAppCommandContext.mockReturnValue(EVERYTHING);
			render(<NativeSearchDialog request={{ revision: 1, initialQuery: "" }} />);
			const input = await screen.findByRole("combobox");
			fireEvent.change(input, { target: { value: ">" } });

			const keysOf = (row: HTMLElement) =>
				Array.from(row.querySelectorAll("kbd"), (cap) => cap.textContent);
			for (const shortcut of resolveShortcuts({})) {
				if (shortcut.id === "switch-desktop") {
					// The range is one row per other Space, each with its own ⌘n.
					for (const [name, digit] of [
						["planner", "2"],
						["api-server", "3"],
					]) {
						const row = await screen.findByRole("option", {
							name: containing(t("search.appCommand.switchToSpace", { name })),
						});
						expect(keysOf(row)).toEqual(["Ctrl", digit]);
					}
					continue;
				}
				const rows = await screen.findAllByRole("option", {
					name: containing(t(shortcut.command)),
				});
				const expected = shortcut.keys.flat();
				expect(
					rows.some((row) =>
						expected.every((key) => keysOf(row).includes(key)),
					),
					shortcut.id,
				).toBe(true);
			}
		});

		it("runs a command only after the palette has closed", async () => {
			mocks.readAppCommandContext.mockReturnValue(EVERYTHING);
			const closedWhenRun: boolean[] = [];
			mocks.runAppCommand.mockImplementation(() => {
				closedWhenRun.push(screen.queryByRole("dialog") === null);
			});
			render(<NativeSearchDialog request={{ revision: 1, initialQuery: "" }} />);
			const input = await screen.findByRole("combobox");
			fireEvent.change(input, { target: { value: "> split right" } });
			fireEvent.keyDown(input, { key: "Enter" });

			await waitFor(() =>
				expect(mocks.runAppCommand).toHaveBeenCalledWith(
					expect.objectContaining({ command: "split-right" }),
				),
			);
			expect(closedWhenRun).toEqual([true]);
		});

		it("switches to the Space a row names once the palette has closed", async () => {
			mocks.readAppCommandContext.mockReturnValue(EVERYTHING);
			const closedWhenRun: boolean[] = [];
			mocks.runAppCommand.mockImplementation(() => {
				closedWhenRun.push(screen.queryByRole("dialog") === null);
			});
			render(<NativeSearchDialog request={{ revision: 1, initialQuery: "" }} />);
			const input = await screen.findByRole("combobox");
			fireEvent.change(input, { target: { value: "> planner" } });
			await screen.findByRole("option", {
				selected: true,
				name: containing(
					t("search.appCommand.switchToSpace", { name: "planner" }),
				),
			});
			fireEvent.keyDown(input, { key: "Enter" });

			await waitFor(() =>
				expect(mocks.runAppCommand).toHaveBeenCalledWith(
					expect.objectContaining({
						command: "switch-desktop",
						spaceId: "desk-2",
					}),
				),
			);
			expect(closedWhenRun).toEqual([true]);
		});

		it("opens an SSH host terminal command once the palette has closed (#4620)", async () => {
			mocks.readAppCommandContext.mockReturnValue({
				...EVERYTHING,
				sshHosts: [
					{
						id: "host-prod",
						name: "prod",
						address: "ubuntu@prod.example.com:22",
					},
				],
			});
			const closedWhenRun: boolean[] = [];
			mocks.runAppCommand.mockImplementation(() => {
				closedWhenRun.push(screen.queryByRole("dialog") === null);
			});
			render(<NativeSearchDialog request={{ revision: 1, initialQuery: "" }} />);
			const input = await screen.findByRole("combobox");
			fireEvent.change(input, { target: { value: "> ssh prod" } });
			await screen.findByRole("option", {
				selected: true,
				name: containing(
					t("search.appCommand.openSshTerminal", { name: "prod" }),
				),
			});
			fireEvent.keyDown(input, { key: "Enter" });

			await waitFor(() =>
				expect(mocks.runAppCommand).toHaveBeenCalledWith(
					expect.objectContaining({
						command: "open-ssh-terminal",
						hostId: "host-prod",
					}),
				),
			);
			expect(closedWhenRun).toEqual([true]);
		});

		it("opens a view by its name, on the rail or not, once the palette has closed (#2847)", async () => {
			const sidebar = useWindowSidebarStore.getState();
			sidebar.setTab("spaces");
			if (sidebar.open) sidebar.toggle();
			render(<NativeSearchDialog request={{ revision: 1, initialQuery: "" }} />);
			const input = await screen.findByRole("combobox");
			fireEvent.change(input, { target: { value: `> ${t("common.file")}` } });
			await screen.findByRole("option", {
				selected: true,
				name: containing(
					t("search.appCommand.showView", { name: t("common.file") }),
				),
			});
			fireEvent.keyDown(input, { key: "Enter" });

			await waitFor(() =>
				expect(useWindowSidebarStore.getState()).toMatchObject({
					tab: "files",
					open: true,
				}),
			);
			expect(screen.queryByRole("dialog")).toBeNull();
		});

		it("opens a plugin's view by name only once the person can see it (#2847)", async () => {
			mocks.pluginsEnabled = [];
			useWindowSidebarStore.setState({ open: false, tab: "spaces" });
			const view = render(<NativeSearchDialog request={{ revision: 1, initialQuery: "" }} />);
			const input = await screen.findByRole("combobox");
			fireEvent.change(input, { target: { value: "> sidebar" } });
			const showBeads = t("search.appCommand.showView", { name: "Beads" });
			const showGitHub = t("search.appCommand.showView", { name: "GitHub" });
			await screen.findByRole("option", {
				name: containing(t("search.appCommand.showView", { name: t("common.file") })),
			});
			expect(screen.queryByRole("option", { name: containing(showGitHub) })).toBeNull();
			expect(screen.queryByRole("option", { name: containing(showBeads) })).toBeNull();
			view.unmount();

			mocks.pluginsEnabled = ["dure.beads"];
			render(<NativeSearchDialog request={{ revision: 2, initialQuery: "" }} />);
			const reopened = await screen.findByRole("combobox");
			fireEvent.change(reopened, { target: { value: "> beads" } });
			await screen.findByRole("option", { selected: true, name: containing(showBeads) });
			fireEvent.keyDown(reopened, { key: "Enter" });
			await waitFor(() =>
				expect(useWindowSidebarStore.getState()).toMatchObject({
					tab: "plugin",
					open: true,
					pluginSelection: {
						containerKey: JSON.stringify(["dure.beads", "dure.beads.views", "dure.beads.work"]),
						viewId: null,
					},
				}),
			);
		});

		it("offers no switch to the Space already shown", async () => {
			mocks.readAppCommandContext.mockReturnValue(EVERYTHING);
			render(<NativeSearchDialog request={{ revision: 1, initialQuery: "" }} />);
			const input = await screen.findByRole("combobox");
			fireEvent.change(input, { target: { value: ">" } });
			await screen.findAllByRole("option");
			expect(
				screen.queryByRole("option", {
					name: containing(
						t("search.appCommand.switchToSpace", { name: "Main" }),
					),
				}),
			).toBeNull();
		});

		it("keeps the palette open on a keyboard-only command", async () => {
			mocks.readAppCommandContext.mockReturnValue(EVERYTHING);
			render(<NativeSearchDialog request={{ revision: 1, initialQuery: "" }} />);
			const input = await screen.findByRole("combobox");
			fireEvent.change(input, { target: { value: "> term kill line" } });
			const row = await screen.findByRole("option", { selected: true });
			expect(row.getAttribute("aria-disabled")).toBe("true");
			fireEvent.keyDown(input, { key: "Enter" });

			expect(screen.getByRole("dialog")).toBeTruthy();
			expect(mocks.runAppCommand).not.toHaveBeenCalled();
		});

		it("hides pane commands when no pane is active", async () => {
			mocks.readAppCommandContext.mockReturnValue({
				...EVERYTHING,
				hasActivePane: false,
			});
			render(<NativeSearchDialog request={{ revision: 1, initialQuery: "" }} />);
			const input = await screen.findByRole("combobox");
			fireEvent.change(input, { target: { value: "> split right" } });
			await waitFor(() =>
				expect(screen.queryByRole("option", { selected: true })).toBeNull(),
			);
		});

		it("shows the palette's own shortcut as the user bound it", async () => {
			useStore.setState({
				shortcutOverrides: {
					"native-search": { mod: true, shift: true, alt: false, key: "k" },
				},
			});
			const view = render(
				<NativeSearchDialog request={{ revision: 1, initialQuery: "" }} />,
			);
			expect(await screen.findByText("Ctrl+Shift+K")).toBeTruthy();
			view.unmount();

			setDesktopPlatform("macos");
			render(<NativeSearchDialog request={{ revision: 1, initialQuery: "" }} />);
			expect(await screen.findByText("⌘⇧K")).toBeTruthy();
			useStore.setState({ shortcutOverrides: {} });
		});
	});

	// The pending flag is only ever consumed by onCloseAutoFocus, which
	// Radix skips entirely when a reopen cancels the unmount. The flag then
	// outlives the request that set it and fires a capture on some later,
	// unrelated close — for a feature whose whole premise is "only on an
	// explicit user action", the wrong failure. Reopening the palette in the
	// same commit as the close is exactly that cancellation.
	it("does not carry a pending feedback request into a palette that reopened", async () => {
		const { rerender } = render(
			<NativeSearchDialog request={{ revision: 1, initialQuery: "" }} />,
		);
		const input = await screen.findByRole("combobox");
		fireEvent.change(input, { target: { value: "> feedback" } });
		await waitFor(() => expect(mocks.requestFeedback).not.toHaveBeenCalled());

		act(() => {
			fireEvent.keyDown(input, { key: "Enter" });
			rerender(<NativeSearchDialog request={{ revision: 2, initialQuery: "" }} />);
		});
		expect(screen.getByRole("dialog")).toBeTruthy();

		// This second close is an ordinary dismissal: the user never asked
		// for feedback in this session of the palette.
		const reopened = await screen.findByRole("combobox");
		fireEvent.keyDown(reopened, { key: "Escape" });
		await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
		expect(mocks.requestFeedback).not.toHaveBeenCalled();
	});
});

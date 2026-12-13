// @vitest-environment jsdom
//
// The source-control screens over a backend that can't reach the SSH Host:
// the connection fails before git runs (offline, server down, Host refused),
// after the check for git has passed. Each screen says so, with the reason,
// and reads again when asked (#1698).

import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import type { IDockviewPanelProps } from "dockview-react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";
import type { Project, SshHostConfig } from "@/types";

const backend = vi.hoisted(() => ({
	invoke: vi.fn(),
	/** Whether ssh_exec_once reaches the Host. */
	reachable: false,
	/** Each command line sent to the Host, reached or not. */
	commands: [] as string[],
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: backend.invoke }));
vi.mock("@/components/workspace/usePaneFirstReveal", () => ({
	usePaneFirstReveal: () => true,
}));
vi.mock("@/lib/scm/scmDetailRelay", () => ({
	consumeFreshScmDetail: () => ({
		kind: "commit",
		ref: "abc123",
		project: { name: "repo", path: "/srv/repo", kind: "ssh", sshHostId: "host-a" },
	}),
	onScmDetail: () => () => {},
	openScmDetailInWindow: vi.fn(),
}));
vi.mock("@/lib/scm/focusCtxBroadcast", () => ({
	useBroadcastFocusCtx: () => null,
}));
vi.mock("@/lib/workspace/window/windows", () => ({
	openSourceControlWindow: vi.fn(),
}));
vi.mock("@/lib/workspace/dock/openScmPanel", () => ({ openGitPanel: vi.fn() }));
vi.mock("@/components/workspace/SecondaryWindowShell", () => ({
	useSecondaryWindowBoot: () => "en",
	SecondaryWindowShell: ({ children }: { children: ReactNode }) => (
		<div>{children}</div>
	),
}));

import { GitPanel } from "@/components/panels/GitPanel";
import { CommitGraph } from "@/components/scm/CommitGraph";
import { SourceControlPane } from "@/components/scm/SourceControlPane";
import { SourceControlWindowRoot } from "@/components/scm/SourceControlWindow";

const REASON = "connect build.example.test:22: Connection refused (os error 61)";

const host: SshHostConfig = {
	id: "host-a",
	name: "Build box",
	host: "build.example.test",
	user: "dev",
	port: 22,
	auth: "auto",
};

const project: Project = {
	id: "repository:/srv/repo",
	name: "repo",
	path: "/srv/repo",
	kind: "ssh",
	sshHostId: "host-a",
	isRepo: true,
};

/** Whether a command line runs this git subcommand (each word is quoted). */
const runs = (cmd: string, subcommand: string) => cmd.includes(` '${subcommand}' `);

/** What git on the Host answers once it is reached. */
function gitAnswer(cmd: string) {
	if (runs(cmd, "rev-parse")) return { code: 0, stdout: "/srv/repo\n", stderr: "" };
	if (runs(cmd, "status")) {
		return { code: 0, stdout: "# branch.head main\n", stderr: "" };
	}
	if (runs(cmd, "log")) {
		return {
			code: 0,
			stdout: `${"a".repeat(40)}\x1faaaaaaa\x1fDev\x1fHEAD -> refs/heads/main\x1f\x1fFirst commit\n`,
			stderr: "",
		};
	}
	if (runs(cmd, "branch")) {
		return { code: 0, stdout: "*refs/heads/main\n refs/heads/topic\n", stderr: "" };
	}
	return { code: 0, stdout: "", stderr: "" };
}

beforeEach(() => {
	backend.reachable = false;
	backend.commands = [];
	backend.invoke.mockReset().mockImplementation(async (cmd: string, args) => {
		if (cmd === "git_availability") return { status: "available" };
		if (cmd === "ssh_exec_once") {
			backend.commands.push(args.cmd);
			// Tauri rejects with the command's error text.
			if (!backend.reachable) throw REASON;
			return gitAnswer(args.cmd);
		}
		return null;
	});
	useStore.setState({ sshHosts: [host], projects: [] });
});

afterEach(() => {
	cleanup();
	useStore.setState({ sshHosts: [] });
});

function gitPaneProps(): IDockviewPanelProps<Record<string, unknown>> {
	const params: Record<string, unknown> = { path: "/srv/repo", source: "ssh", hostId: "host-a" };
	return { params, api: {} } as IDockviewPanelProps<Record<string, unknown>>;
}

/** Radix menu triggers open on pointerdown. */
function openMenu(el: HTMLElement) {
	fireEvent.pointerDown(el, { button: 0, ctrlKey: false });
}

/** The alert names the Host it couldn't reach and gives the backend's reason. */
async function unreachableAlert(): Promise<HTMLElement> {
	const alert = await screen.findByRole("alert");
	expect(alert.textContent).toContain(t("scm.hostUnreachable", { host: "Build box" }));
	expect(alert.textContent).toContain(REASON);
	return alert;
}

describe("the Git pane on a Host it can't reach", () => {
	it("says so when reading the checkout, and reads again on Refresh", async () => {
		render(<GitPanel {...gitPaneProps()} />);
		const alert = await unreachableAlert();
		expect(screen.queryByRole("button", { name: "Fetch" })).toBeNull();

		backend.reachable = true;
		fireEvent.click(within(alert).getByRole("button", { name: t("common.refresh") }));
		await screen.findByText(t("panels.git.cleanWorkingTree"));
		expect(screen.queryByRole("alert")).toBeNull();
	});

	it("says so where the output goes when Fetch can't reach it, and the buttons are ready again", async () => {
		backend.reachable = true;
		render(<GitPanel {...gitPaneProps()} />);
		await screen.findByText(t("panels.git.cleanWorkingTree"));

		backend.reachable = false;
		backend.commands = [];
		fireEvent.click(screen.getByRole("button", { name: "Fetch" }));
		await unreachableAlert();
		// The checkout isn't read again: that would only ask the Host again.
		expect(backend.commands).toHaveLength(1);
		expect(screen.getByRole("button", { name: "Fetch" })).toHaveProperty("disabled", false);

		// The next action starts with a clean output area.
		backend.reachable = true;
		fireEvent.click(screen.getByRole("button", { name: "Pull" }));
		await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
	});
});

describe("the commit graph on a Host it can't reach", () => {
	const graph = () => (
		<CommitGraph project={project} width={400} viewAsTree={false} onViewAsTree={() => {}} />
	);

	it("says so instead of loading for ever, and reads again on Refresh", async () => {
		render(graph());
		const alert = await unreachableAlert();
		expect(screen.queryByText(t("common.loading"))).toBeNull();

		backend.reachable = true;
		fireEvent.click(within(alert).getByRole("button", { name: t("common.refresh") }));
		await screen.findByText("First commit");
	});

	it("reads the graph again after a checkout that can't reach it, and says why in the menu", async () => {
		backend.reachable = true;
		render(graph());
		await screen.findByText("First commit");

		backend.reachable = false;
		backend.commands = [];
		openMenu(screen.getByLabelText(t("scm.graph.checkoutBranch")));
		fireEvent.click(await screen.findByRole("menuitem", { name: "topic" }));
		await unreachableAlert();
		expect(runs(backend.commands[0], "checkout")).toBe(true);
		expect(backend.commands.some((c) => runs(c, "log"))).toBe(true);

		const more = screen.getAllByLabelText(t("scm.pane.more"));
		openMenu(more[more.length - 1]);
		await waitFor(() => expect(screen.getAllByRole("alert")).toHaveLength(2));
	});
});

describe("the Source Control window's detail on a Host it can't reach", () => {
	it("says so instead of loading for ever, and reads again on Refresh", async () => {
		render(<SourceControlWindowRoot />);
		const alert = await unreachableAlert();
		expect(screen.queryByText(t("common.loading"))).toBeNull();

		backend.reachable = true;
		fireEvent.click(within(alert).getByRole("button", { name: t("common.refresh") }));
		await screen.findByText(t("scm.status.noChanges"));
		expect(screen.queryByRole("alert")).toBeNull();
	});
});

describe("source control in the sidebar on a Host it can't reach", () => {
	const focus = { key: "pane-1", cwd: "/srv/repo", source: "ssh" as const, hostId: "host-a", label: "repo" };

	it("says so under the card while a refresh can't reach it, and stops once one does", async () => {
		backend.reachable = true;
		const { rerender } = render(<SourceControlPane ctxOverride={focus} refreshSignal={0} />);
		await screen.findByText("First commit");

		backend.reachable = false;
		rerender(<SourceControlPane ctxOverride={focus} refreshSignal={1} />);
		// The card stays, with the note under it, and the graph says so too.
		await waitFor(() => expect(screen.getAllByRole("alert")).toHaveLength(2));
		expect(screen.getByText(t("common.changes"))).toBeTruthy();

		backend.reachable = true;
		rerender(<SourceControlPane ctxOverride={focus} refreshSignal={2} />);
		await screen.findByText("First commit");
		await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
	});

	it("says so instead of loading for ever, and reads again on Refresh", async () => {
		render(<SourceControlPane ctxOverride={focus} />);
		const alert = await unreachableAlert();
		expect(screen.queryByText(t("common.loading"))).toBeNull();

		backend.reachable = true;
		fireEvent.click(within(alert).getByRole("button", { name: t("common.refresh") }));
		await screen.findByText("First commit");
	});
});

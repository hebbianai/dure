// @vitest-environment jsdom
import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import type { IDockviewPanelProps } from "dockview-react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { GitPanel } from "./GitPanel";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";

const mocks = vi.hoisted(() => ({
	invoke: vi.fn(),
	gitInfo: vi.fn(),
	gitExec: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@/components/workspace/usePaneFirstReveal", () => ({
	usePaneFirstReveal: () => true,
}));
vi.mock("@/lib/scm/history/git", () => ({
	gitInfo: mocks.gitInfo,
	gitExec: mocks.gitExec,
	gitRemoteUrl: vi.fn(),
}));

function paneProps(
	params: Record<string, unknown>,
): IDockviewPanelProps<Record<string, unknown>> {
	return { params, api: {} } as IDockviewPanelProps<Record<string, unknown>>;
}

const props = paneProps({ path: "/work/repo", source: "local" });

beforeEach(() => {
	vi.resetAllMocks();
	useStore.setState({ projects: [] });
	mocks.gitInfo.mockResolvedValue({
		branch: "main",
		ahead: 0,
		behind: 0,
		files: [],
	});
	mocks.gitExec.mockResolvedValue({ code: 0, stdout: "", stderr: "" });
});
afterEach(cleanup);

describe("Git availability in source control", () => {
	it("shows installation guidance instead of a clean working tree or mutation buttons when Git is missing", async () => {
		mocks.invoke.mockResolvedValue({ status: "missing" });
		render(<GitPanel {...props} />);
		await screen.findByText(t("panels.git.availability.missing"));
		expect(screen.queryByText(t("panels.git.cleanWorkingTree"))).toBeNull();
		expect(screen.queryByRole("button", { name: "Pull" })).toBeNull();
		expect(mocks.gitInfo).not.toHaveBeenCalled();
		expect(mocks.gitExec).not.toHaveBeenCalled();
	});

	it("rechecks after installation and restores Git actions", async () => {
		mocks.invoke
			.mockResolvedValueOnce({ status: "missing" })
			.mockResolvedValue({ status: "available" });
		render(<GitPanel {...props} />);
		fireEvent.click(
			await screen.findByRole("button", {
				name: t("panels.git.availability.recheck"),
			}),
		);
		await screen.findByText(t("panels.git.cleanWorkingTree"));
		fireEvent.click(screen.getByRole("button", { name: "Fetch" }));
		await waitFor(() =>
			expect(mocks.gitExec).toHaveBeenCalledWith(
				expect.objectContaining({ path: "/work/repo", kind: "local" }),
				["fetch", "--all", "--prune"],
			),
		);
	});
});

describe("Git panel for a checkout (#1105)", () => {
	beforeEach(() => {
		mocks.invoke.mockResolvedValue({ status: "available" });
	});

	it("keeps focus on Git actions and preserves the draft and scroll position across renders", async () => {
		const { rerender } = render(<GitPanel {...props} />);
		const changes = await screen.findByText(t("panels.git.cleanWorkingTree"));
		const list = changes.parentElement!;
		const message = screen.getByPlaceholderText(t("panels.git.commitMessagePlaceholder")) as HTMLTextAreaElement;
		fireEvent.change(message, { target: { value: "Draft" } });
		list.scrollTop = 30;
		const fetch = screen.getByRole("button", { name: "Fetch" });
		fetch.focus();
		rerender(<GitPanel {...props} />);
		expect(document.activeElement).toBe(fetch);
		expect(screen.getByPlaceholderText(message.placeholder)).toHaveProperty("value", "Draft");
		expect(screen.getByText(t("panels.git.cleanWorkingTree")).parentElement?.scrollTop).toBe(30);
	});

	it("runs git in the checkout it names, with no project registered there", async () => {
		render(
			<GitPanel {...paneProps({ path: "/work/repo/.worktrees/fix", source: "local" })} />,
		);
		await screen.findByText(t("panels.git.cleanWorkingTree"));
		expect(mocks.gitInfo).toHaveBeenCalledWith(
			expect.objectContaining({ path: "/work/repo/.worktrees/fix", kind: "local" }),
		);
		fireEvent.click(screen.getByRole("button", { name: "Pull" }));
		await waitFor(() =>
			expect(mocks.gitExec).toHaveBeenCalledWith(
				expect.objectContaining({ path: "/work/repo/.worktrees/fix" }),
				["pull"],
			),
		);
	});

	it("says git cannot read a checkout that is gone, in git's words too, and offers no Git actions", async () => {
		const said = "fatal: cannot change to '/work/gone': No such file or directory";
		mocks.gitInfo.mockResolvedValueOnce({
			unreadable: { code: 128, stdout: "", stderr: `${said}\n` },
		});
		render(<GitPanel {...paneProps({ path: "/work/gone", source: "local" })} />);

		const alert = await screen.findByRole("alert");
		expect(alert.textContent).toContain(t("scm.status.unreadable"));
		expect(alert.textContent).toContain(said);
		expect(screen.queryByText(t("panels.git.cleanWorkingTree"))).toBeNull();
		expect(screen.queryByRole("button", { name: "Fetch" })).toBeNull();
		expect(screen.queryByPlaceholderText(t("panels.git.commitMessagePlaceholder"))).toBeNull();

		// A folder that comes back is read again on Refresh.
		fireEvent.click(screen.getByRole("button", { name: t("common.refresh") }));
		await screen.findByText(t("panels.git.cleanWorkingTree"));
		expect(screen.queryByRole("alert")).toBeNull();
	});

	it("says the project is gone for a pane saved under a project that no longer exists", async () => {
		render(<GitPanel {...paneProps({ projectId: "removed" })} />);
		await screen.findByText(t("common.projectNotFound"));
		expect(mocks.gitInfo).not.toHaveBeenCalled();
	});
});

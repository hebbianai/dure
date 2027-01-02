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
import { setLang, t } from "@/lib/i18n";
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

describe("Git panel push review", () => {
  afterEach(() => setLang("ko"));

  it.each([1, 2])("asks without claiming addresses are new when history is unavailable (count %i)", async (count) => {
    setLang("en");
    const commits = ["a".repeat(40), "b".repeat(40)].slice(0, count);
    mocks.invoke.mockImplementation(async (command: string) => command === "git_push_warning"
      ? { visibility: "public", count, commits, historyUnchecked: true }
      : { status: "available" });
    render(<GitPanel {...props} />);
    fireEvent.click(await screen.findByRole("button", { name: "Push" }));
    const dialog = await screen.findByRole("dialog");
    expect(dialog.textContent).toContain("Dure couldn't check whether");
    expect(dialog.textContent).toContain("this repository's history");
    expect(dialog.textContent).not.toContain("history yet");
    expect(dialog.textContent).toContain(t("scm.push.uncheckedPublic"));
    expect(dialog.textContent).not.toContain(t("scm.push.public"));
    for (const id of commits) expect(dialog.textContent).toContain(id.slice(0, 8));
    fireEvent.click(screen.getByRole("button", { name: t("common.cancel") }));
    expect(mocks.gitExec).not.toHaveBeenCalled();
  });

  for (const commit of [false, true]) {
    it.each(["cancel", "push"])(`checks before pushing (commit first: ${commit}) on %s`, async (choice) => {
      let checks = 0;
      const commits = ["1", "2", "3", "4"].map((char) => char.repeat(40));
      mocks.invoke.mockImplementation(async (command: string) => {
        if (command !== "git_push_warning") return { status: "available" };
        checks++;
        return { visibility: "unknown", count: 4, commits: checks === 1 ? commits : [...commits.slice(0, 3), "5".repeat(40)] };
      });
      render(<GitPanel {...props} />);
      await screen.findByText(t("panels.git.cleanWorkingTree"));
      if (commit) fireEvent.change(screen.getByPlaceholderText(t("panels.git.commitMessagePlaceholder")), { target: { value: "work" } });
      fireEvent.click(screen.getByRole("button", { name: commit ? t("panels.git.commitAndPush") : "Push" }));
      const calls = (verb: string) => mocks.gitExec.mock.calls.filter(([, args]) => args.includes(verb));
      const dialog = await screen.findByRole("dialog");
      expect(dialog.textContent).toContain(t("scm.push.unknown"));
      expect(dialog.textContent).toContain("3333333");
      expect(dialog.textContent).not.toContain("4444444");
      expect(calls("commit")).toHaveLength(commit ? 1 : 0);
      expect(calls("push")).toHaveLength(0);
      const accept = () => fireEvent.click(screen.getByRole("button", { name: t("scm.push.anyway") }));
      if (choice === "push") {
        accept();
        await waitFor(() => expect(checks).toBe(2));
        expect(calls("push")).toHaveLength(0);
        accept();
        await waitFor(() => expect(calls("push")).toHaveLength(1));
        expect(checks).toBe(3);
      } else {
        fireEvent.click(screen.getByRole("button", { name: t("common.cancel") }));
        await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
        expect(calls("push")).toHaveLength(0);
      }
      expect(calls("commit")).toHaveLength(commit ? 1 : 0);
    });
  }

  it("shows the company notice only after a successful internal push", async () => {
    mocks.invoke.mockImplementation(async (command: string) => command === "git_push_warning"
      ? { visibility: "internal", count: 1, commits: ["a".repeat(40)] }
      : { status: "available" });
    let finish!: (value: unknown) => void;
    mocks.gitExec.mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
    render(<GitPanel {...props} />);
    fireEvent.click(await screen.findByRole("button", { name: "Push" }));
    await waitFor(() => expect(mocks.gitExec).toHaveBeenCalled());
    const notice = t("scm.push.internalOne", { count: 1, ids: "aaaaaaaa" });
    expect(screen.queryByText(notice)).toBeNull();
    finish({ code: 0, stdout: "", stderr: "" });
    expect(await screen.findByText(notice)).toBeTruthy();
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});

it("dismisses a late question when the pane changes repository", async () => {
  let finish!: (value: unknown) => void;
  mocks.invoke.mockImplementation(async (command: string) => command === "git_push_warning"
    ? new Promise((resolve) => { finish = resolve; })
    : { status: "available" });
  const { rerender } = render(<GitPanel {...props} />);
  fireEvent.click(await screen.findByRole("button", { name: "Push" }));
  await waitFor(() => expect(finish).toBeTypeOf("function"));
  rerender(<GitPanel {...paneProps({ path: "/work/other", source: "local" })} />);
  finish({ visibility: "public", count: 1, commits: ["a".repeat(40)] });
  await waitFor(() => expect(screen.getByRole("button", { name: "Push" })).toHaveProperty("disabled", false));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(mocks.gitExec).not.toHaveBeenCalled();
});

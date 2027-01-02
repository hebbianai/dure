// @vitest-environment jsdom
//
// 시안 2391:49612 반영으로 UI가 두 군데서 걷혔다: "변경 내용" 줄의 아이콘 세 개와
// 기본 버튼에 붙어 있던 커밋 변형 셰브런. 걷은 것들이 갈 곳을 잃지 않았는지가
// 이 파일이 지키는 계약이다 — 시안대로 비운 자리가 곧 기능 삭제가 되면 안 된다.

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FocusCtxSnapshot } from "@/lib/scm/focusCtxBroadcast";
import { t } from "@/lib/i18n";
import { dismissShownToasts, shownToasts } from "@/test/shownToasts";

const mocks = vi.hoisted(() => ({
  gitAvailability: vi.fn(),
  gitPushWarning: vi.fn(),
  gitExec: vi.fn(),
  gitInfo: vi.fn(),
  gitLog: vi.fn(),
  gitBranches: vi.fn(),
  openSourceControlWindow: vi.fn(),
  openGitPanel: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@/lib/ipc/git", async (original) => ({
  ...(await original<object>()),
  gitAvailability: mocks.gitAvailability,
  gitPushWarning: mocks.gitPushWarning,
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ confirm: vi.fn(), message: vi.fn() }));
vi.mock("@/lib/scm/history/git", () => ({
  gitExec: mocks.gitExec,
  gitInfo: mocks.gitInfo,
  gitLog: mocks.gitLog,
  gitBranches: mocks.gitBranches,
}));
vi.mock("@/lib/workspace/window/windows", () => ({
  openSourceControlWindow: mocks.openSourceControlWindow,
}));
vi.mock("@/lib/scm/scmDetailRelay", () => ({ openScmDetailInWindow: vi.fn() }));
vi.mock("@/lib/workspace/dock/openScmPanel", () => ({
  openGitPanel: mocks.openGitPanel,
}));

import { SourceControlPane } from "@/components/scm/SourceControlPane";
import { useStore } from "@/store";

const focus: FocusCtxSnapshot = {
  key: "pane-1",
  cwd: "/repo",
  source: "local",
  label: "repo",
};

/** Radix 트리거는 pointerdown에서 연다 — click만으로는 메뉴가 뜨지 않는다. */
function openMenu(el: HTMLElement) {
  fireEvent.pointerDown(el, { button: 0, ctrlKey: false });
}

/** 레포 줄의 ⋯ — 이 패널의 세 ⋯ 중 유일하게 "Git 액션"으로 불린다. */
function repoOverflow(): HTMLElement {
  return screen.getByLabelText("Git 액션");
}

/** The graph toolbar's ⋯ — the last of the two named "More". */
function graphOverflow(): HTMLElement {
  const more = screen.getAllByLabelText(t("scm.pane.more"));
  return more[more.length - 1];
}

type Reply = { stdout?: string; stderr?: string; code?: number };

/** git answers a command, named by its whole argv or by its subcommand, as
 *  given; everything else, the repository lookup included, succeeds. */
function answer(replies: Record<string, Reply>) {
  mocks.gitExec.mockImplementation(async (_project, args: string[]) => {
    const subcommand = args.find((arg) => !arg.startsWith("-") && !arg.includes("=")) ?? "";
    return { stdout: "/repo\n", stderr: "", code: 0, ...(replies[args.join(" ")] ?? replies[subcommand]) };
  });
}

const refused = (stderr: string, stdout = ""): Reply => ({ stdout, stderr, code: 1 });

/** `push --porcelain` refusing main for the given reason. */
const pushRefused = (reason: string): Reply =>
  refused(
    "error: failed to push some refs to 'origin'\n",
    `To origin\n!\trefs/heads/main:refs/heads/main\t[rejected] (${reason})\nDone\n`,
  );

/** What each failure note says: its sentence, then git's words. */
async function failureNotes(count = 1): Promise<string[][]> {
  await waitFor(() => expect(screen.getAllByRole("alert")).toHaveLength(count));
  return screen
    .getAllByRole("alert")
    .map((note) => [...note.querySelectorAll("p")].map((line) => line.textContent ?? ""));
}

/** The card's primary button, which syncs while the branch is ahead or behind. */
async function cardSyncButton(): Promise<HTMLElement> {
  const button = (await screen.findByText("변경 내용 동기화")).closest("button");
  if (!button) throw new Error("기본 버튼을 찾지 못했습니다");
  return button;
}

/** Opens ⋯ → Commit on the repository row. */
async function openCommitMenu() {
  openMenu(repoOverflow());
  fireEvent.click(await screen.findByRole("menuitem", { name: "커밋" }));
  return screen.findByRole("menuitem", { name: "마지막 커밋 취소" });
}

beforeEach(() => {
  mocks.gitAvailability.mockReset().mockResolvedValue({ status: "available" });
  mocks.gitPushWarning.mockReset().mockResolvedValue(null);
  mocks.gitExec.mockReset();
  mocks.gitInfo.mockReset();
  mocks.gitLog.mockReset();
  mocks.gitBranches.mockReset();
  mocks.openSourceControlWindow.mockReset();
  mocks.openGitPanel.mockReset();
  // rev-parse --show-toplevel(리포 판정)과 이후 커밋 명령이 모두 여기로 온다.
  mocks.gitExec.mockResolvedValue({ stdout: "/repo\n", stderr: "", code: 0 });
  mocks.gitInfo.mockResolvedValue({ branch: "main", ahead: 0, behind: 0, files: [] });
  mocks.gitLog.mockResolvedValue([]);
  mocks.gitBranches.mockResolvedValue({ current: "main", local: [], remote: [] });
});

afterEach(() => {
  cleanup();
  dismissShownToasts();
  useStore.setState({ focusCtx: null, projects: [] });
});

describe("SourceControlPane — 시안 2391:49612", () => {
  it("guides missing Git instead of showing an empty repository or Git actions", async () => {
    mocks.gitAvailability.mockResolvedValue({ status: "missing" });
    render(<SourceControlPane ctxOverride={focus} />);
    await screen.findByText(t("panels.git.availability.missing"));
    expect(screen.queryByLabelText(t("scm.actions.menuLabel"))).toBeNull();
    expect(mocks.gitInfo).not.toHaveBeenCalled();
    expect(mocks.gitExec).not.toHaveBeenCalled();
  });

  it("preserves a commit draft while the selected SSH host is rechecked", async () => {
    const remote = { id: "remote", name: "Remote", host: "remote.example.test", user: "dev", port: 2222, auth: "auto" as const };
    useStore.setState({ sshHosts: [remote] });
    render(<SourceControlPane ctxOverride={{ ...focus, source: "ssh", hostId: remote.id }} />);
    const input = await screen.findByPlaceholderText(t("scm.commit.messagePlaceholder"));
    fireEvent.change(input, { target: { value: "keep my draft" } });
    let finish!: (value: { status: "available" }) => void;
    mocks.gitAvailability.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
    act(() => useStore.setState({ sshHosts: [{ ...remote, name: "Renamed host" }] }));
    await screen.findByText(t("panels.git.availability.checking"));
    await act(async () => finish({ status: "available" }));
    await waitFor(() => expect((screen.getByPlaceholderText(t("scm.commit.messagePlaceholder")) as HTMLInputElement).value).toBe("keep my draft"));
  });

  it("좁은 사이드바에서도 그래프 액션을 모두 노출한다", async () => {
    render(<SourceControlPane ctxOverride={focus} />);

    expect(await screen.findByRole("button", { name: "현재 커밋으로" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "브랜치 체크아웃" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "변경 내용 동기화" })).toBeTruthy();
  });

  it("변경 내용 줄은 라벨뿐이고, 그 줄이 들고 있던 액션은 패널 헤더 ⋯에 있다", async () => {
    render(<SourceControlPane ctxOverride={focus} />);
    await screen.findByText("변경 내용");

    // 걷어낸 인라인 아이콘 셋: 보기 토글·모두 접기는 더 이상 버튼이 아니다.
    expect(screen.queryByRole("button", { name: "트리로 보기" })).toBeNull();
    expect(screen.queryByRole("button", { name: "모두 접기" })).toBeNull();

    // 헤더 ⋯ 하나가 그 셋을 전부 받는다.
    openMenu(screen.getAllByLabelText("더보기")[0]);
    await screen.findByText("모두 접기");
    expect(screen.getByText("새로고침")).toBeTruthy();
    expect(screen.getByText("목록으로 보기")).toBeTruthy();
    expect(screen.getByText("트리로 보기")).toBeTruthy();
  });

  it("사이드바에서만 '새 창으로 열기'가 뜬다 — 별도 창(미러)에서는 자기 자신을 다시 열 수 없다", async () => {
    // ctxOverride === undefined 가 사이드바 호스팅 신호다. 그 경로에서도
    // 메뉴가 서려면 저장소가 있어야 하므로 포커스는 스토어로 넣는다.
    useStore.setState({ focusCtx: focus });
    const { unmount } = render(<SourceControlPane />);
    await screen.findByText("변경 내용");
    openMenu(screen.getAllByLabelText("더보기")[0]);
    await screen.findByText("새 창으로 열기");
    unmount();
    cleanup();

    render(<SourceControlPane ctxOverride={focus} />);
    await screen.findByText("변경 내용");
    openMenu(screen.getAllByLabelText("더보기")[0]);
    await screen.findByText("모두 접기");
    expect(screen.queryByText("새 창으로 열기")).toBeNull();
  });

  it("저장소가 없으면 헤더 ⋯를 아예 걸지 않는다 — 모든 항목이 무동작인 메뉴다", async () => {
    render(<SourceControlPane ctxOverride={null} />);
    await screen.findByText(
      "패널(에이전트·터미널)을 선택하면 그 작업 폴더의 git 저장소가 여기 표시됩니다.",
    );
    expect(screen.queryByLabelText("더보기")).toBeNull();
  });

  it("새로고침은 git 상태만 다시 읽는다 — 쓰던 커밋 메시지를 날리지 않는다", async () => {
    render(<SourceControlPane ctxOverride={focus} />);
    const input = await screen.findByPlaceholderText("메시지");
    fireEvent.change(input, { target: { value: "쓰던 초안" } });

    const before = mocks.gitInfo.mock.calls.length;
    openMenu(screen.getAllByLabelText("더보기")[0]);
    fireEvent.click(await screen.findByText("새로고침"));

    // 다시 읽기는 실제로 일어나고,
    await waitFor(() => expect(mocks.gitInfo.mock.calls.length).toBeGreaterThan(before));
    // 초안은 그대로다 (카드가 리마운트되면 빈 문자열로 돌아간다).
    expect((screen.getByPlaceholderText("메시지") as HTMLInputElement).value).toBe("쓰던 초안");
  });

  it("셰브런이 사라진 뒤에도 커밋 변형은 레포 줄 ⋯에서 열린다", async () => {
    render(<SourceControlPane ctxOverride={focus} />);
    await screen.findByText("변경 내용");

    // 쪼갠 버튼은 없다 — 커밋 옵션을 여는 셰브런이 사라졌다.
    expect(screen.queryByRole("button", { name: "커밋 옵션" })).toBeNull();

    openMenu(repoOverflow());
    // git 액션은 그대로, 커밋 변형이 그 위에 얹혔다. ("커밋"은 기본 버튼에도
    // 있으므로 menuitem 역할로 좁힌다.)
    const trigger = await screen.findByRole("menuitem", { name: "커밋" });
    expect(screen.getByText("풀 (Pull)")).toBeTruthy();

    fireEvent.click(trigger);
    await screen.findByText("커밋 수정 (Amend)");
    expect(screen.getByText("커밋 (Signed Off)")).toBeTruthy();
    expect(screen.getByText("마지막 커밋 취소")).toBeTruthy();
  });

  it("기본 버튼 하나가 메시지를 커밋한다", async () => {
    render(<SourceControlPane ctxOverride={focus} />);
    const input = await screen.findByPlaceholderText("메시지");

    const commitButton = screen.getByRole("button", { name: "커밋" });
    expect((commitButton as HTMLButtonElement).disabled).toBe(true);

    fireEvent.change(input, { target: { value: "fix: 무언가" } });
    expect((commitButton as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(commitButton);

    await waitFor(() =>
      expect(mocks.gitExec).toHaveBeenCalledWith(
        expect.objectContaining({ path: "/repo" }),
        ["commit", "-m", "fix: 무언가"],
      ),
    );
  });

  it("syncs by a fast-forward pull, then a push, and says what a diverged branch needs", async () => {
    mocks.gitInfo.mockResolvedValue({ branch: "main", ahead: 1, behind: 1, files: [] });
    answer({
      pull: refused("fatal: Not possible to fast-forward, aborting.\n"),
      "rev-list": { stdout: "1\t1\n" },
      push: pushRefused("non-fast-forward"),
    });
    render(<SourceControlPane ctxOverride={focus} />);

    fireEvent.click(await cardSyncButton());

    expect(await failureNotes()).toEqual([
      [
        t("scm.sync.diverged"),
        "fatal: Not possible to fast-forward, aborting.\nerror: failed to push some refs to 'origin'",
      ],
    ]);
    const runs = mocks.gitExec.mock.calls.map(([, args]) => args.join(" "));
    const pull = runs.indexOf("-c advice.diverging=false pull --ff-only");
    expect(runs.slice(pull, pull + 3)).toEqual([
      "-c advice.diverging=false pull --ff-only",
      "rev-list --left-right --count HEAD...@{upstream}",
      "-c advice.pushUpdateRejected=false push --porcelain",
    ]);
  });

  it("says the remote has new commits when the push is refused after a pull that went through, in the card and the graph alike", async () => {
    mocks.gitInfo.mockResolvedValue({ branch: "main", ahead: 1, behind: 0, files: [] });
    answer({ push: pushRefused("fetch first") });
    const said = [t("scm.sync.remoteAhead"), "error: failed to push some refs to 'origin'"];
    render(<SourceControlPane ctxOverride={focus} />);

    fireEvent.click(await cardSyncButton());
    expect(await failureNotes()).toEqual([said]);

    fireEvent.click(screen.getByRole("button", { name: "변경 내용 동기화" }));
    await waitFor(() =>
      expect(mocks.gitExec.mock.calls.filter(([, args]) => args.includes("push"))).toHaveLength(2),
    );
    // The graph toolbar's ⋯ is the last of the pane's "더보기" buttons.
    const graphMenus = screen.getAllByLabelText("더보기");
    openMenu(graphMenus[graphMenus.length - 1]);
    expect(await failureNotes(2)).toEqual([said, said]);
  });

  it("leads a failure it cannot name with Sync failed and keeps git's words below", async () => {
    mocks.gitInfo.mockResolvedValue({ branch: "topic", ahead: 1, behind: 0, files: [] });
    answer({ push: refused("fatal: The current branch topic has no upstream branch.\n") });
    render(<SourceControlPane ctxOverride={focus} />);

    fireEvent.click(await cardSyncButton());

    expect(await failureNotes()).toEqual([
      [t("scm.sync.failed"), "fatal: The current branch topic has no upstream branch."],
    ]);
  });

  it("says under the card why Undo Last Commit failed", async () => {
    answer({ reset: refused("fatal: cannot lock ref 'HEAD': Unable to create 'HEAD.lock': File exists.\n") });
    render(<SourceControlPane ctxOverride={focus} />);
    await screen.findByText("변경 내용");

    fireEvent.click(await openCommitMenu());

    expect(await failureNotes()).toEqual([
      [t("scm.commit.undoFailed"), "fatal: cannot lock ref 'HEAD': Unable to create 'HEAD.lock': File exists."],
    ]);
    expect(mocks.gitExec).toHaveBeenCalledWith(expect.objectContaining({ path: "/repo" }), [
      "reset",
      "--soft",
      "HEAD~1",
    ]);
  });

  it("offers no Undo Last Commit on a repository's first commit", async () => {
    answer({ "rev-parse --verify --quiet HEAD~1": { code: 1, stdout: "" } });
    render(<SourceControlPane ctxOverride={focus} />);
    await screen.findByText("변경 내용");

    const undo = await openCommitMenu();

    await waitFor(() => expect(undo.getAttribute("aria-disabled")).toBe("true"));
  });

  it("분할선을 콘텐츠보다 크게 끌 수 없고, 더블클릭이 자동 높이로 되돌린다", async () => {
    render(<SourceControlPane ctxOverride={focus} />);
    await screen.findByText("변경 내용");
    const handle = document.querySelector<HTMLElement>('[data-slot="scm-resize-handle"]')!;
    const changes = handle.previousElementSibling as HTMLElement;

    // 기본은 콘텐츠 높이 — 인라인 height가 없다.
    expect(changes.style.height).toBe("");
    expect(changes.classList.contains("shrink")).toBe(true);

    // 아래로 크게 끌어도 콘텐츠 높이(jsdom에서 scrollHeight=0 → 하한 64)를 넘지 않는다.
    fireEvent.mouseDown(handle, { clientY: 100 });
    fireEvent.mouseMove(window, { clientY: 900 });
    fireEvent.mouseUp(window);
    const stretched = changes.style.height;
    expect(stretched).toBe("64px");
    expect(changes.classList.contains("shrink")).toBe(true);

    // 한 번 끌고 나면 예전에는 자동으로 못 돌아갔다 — 더블클릭이 그 길이다.
    fireEvent.doubleClick(handle);
    expect(changes.style.height).toBe("");
    expect(changes.classList.contains("shrink")).toBe(true);
  });

  it("keeps a long change list in its own scroll viewport without displacing the graph", async () => {
    mocks.gitInfo.mockResolvedValue({
      branch: "main",
      ahead: 0,
      behind: 0,
      files: Array.from({ length: 30 }, (_, index) => ({
        xy: " M",
        path: `src/file-${index}.ts`,
      })),
    });
    render(<SourceControlPane ctxOverride={focus} />);
    await screen.findByText("file-29.ts");
    const handle = document.querySelector<HTMLElement>('[data-slot="scm-resize-handle"]')!;
    const changes = handle.previousElementSibling as HTMLElement;
    const graph = handle.nextElementSibling as HTMLElement;

    expect(changes.classList.contains("shrink")).toBe(true);
    expect(graph.classList.contains("min-h-[120px]")).toBe(true);
  });

  it("ahead/behind가 있으면 같은 자리가 동기화 버튼이 된다", async () => {
    mocks.gitInfo.mockResolvedValue({ branch: "main", ahead: 2, behind: 11, files: [] });
    render(<SourceControlPane ctxOverride={focus} />);

    // 아래 그래프 툴바에도 같은 이름의 아이콘 버튼이 있다 — 라벨 텍스트를
    // 가진 쪽(카드의 기본 버튼)만 고른다.
    const label = await screen.findByText("변경 내용 동기화");
    const sync = label.closest("button");
    if (!sync) throw new Error("기본 버튼을 찾지 못했습니다");
    expect(sync.textContent).toContain("11↓");
    expect(sync.textContent).toContain("2↑");
    // 메시지가 비어 있어도 동기화는 눌린다 — 커밋과 달리 초안이 필요 없다.
    expect(sync.disabled).toBe(false);
  });
});

describe("Show Git Output (#1086, #1105)", () => {
  const registered = {
    id: "proj-repo",
    name: "Dure",
    path: "/repo",
    kind: "local" as const,
    isRepo: true,
  };

  /** Both ⋯ menus that carry the item — the repository row's and the graph
   *  toolbar's — each with an entry that shows the menu has opened. */
  const menus = [
    { open: repoOverflow, opened: () => t("scm.actions.fetch") },
    { open: graphOverflow, opened: () => t("scm.view.asList") },
  ];

  async function showGitOutputItems(): Promise<(HTMLElement | null)[]> {
    const items: (HTMLElement | null)[] = [];
    for (const menu of menus) {
      openMenu(menu.open());
      await screen.findByText(menu.opened());
      items.push(screen.queryByText(t("scm.actions.showGitOutput")));
      fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
      await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    }
    return items;
  }

  /** Clicks Show Git Output in both menus; each opens the same location. */
  async function openedFromBothMenus(): Promise<unknown[]> {
    const opened: unknown[] = [];
    for (const menu of menus) {
      mocks.openGitPanel.mockClear();
      openMenu(menu.open());
      fireEvent.click(await screen.findByText(t("scm.actions.showGitOutput")));
      expect(mocks.openGitPanel).toHaveBeenCalledOnce();
      opened.push(mocks.openGitPanel.mock.calls[0]);
      await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    }
    expect(opened[1]).toEqual(opened[0]);
    return opened[0] as unknown[];
  }

  it("opens the registered project's checkout under the project's name", async () => {
    useStore.setState({ focusCtx: focus, projects: [registered], activeSpaceId: "space-1" });
    render(<SourceControlPane />);
    await screen.findByText("변경 내용");

    expect(await openedFromBothMenus()).toEqual([
      "space-1",
      expect.objectContaining({ path: "/repo", kind: "local", name: "Dure" }),
    ]);
  });

  it("opens a linked worktree's own checkout, not its project's", async () => {
    // The sidebar reads the root of the folder in focus: the worktree.
    mocks.gitExec.mockResolvedValue({ stdout: "/repo/.worktrees/fix\n", stderr: "", code: 0 });
    useStore.setState({
      focusCtx: { ...focus, cwd: "/repo/.worktrees/fix/src" },
      projects: [registered],
      activeSpaceId: "space-1",
    });
    render(<SourceControlPane />);
    await screen.findByText("변경 내용");

    expect(await openedFromBothMenus()).toEqual([
      "space-1",
      expect.objectContaining({ path: "/repo/.worktrees/fix", kind: "local", name: "fix" }),
    ]);
  });

  it("opens a folder nobody added, over SSH, by its folder name", async () => {
    mocks.gitExec.mockResolvedValue({ stdout: "/srv/tools\n", stderr: "", code: 0 });
    useStore.setState({
      focusCtx: { ...focus, cwd: "/srv/tools", source: "ssh", hostId: "host-a" },
      sshHosts: [
        { id: "host-a", name: "Build box", host: "build.example.test", user: "dev", port: 22, auth: "auto" },
      ],
      projects: [registered],
      activeSpaceId: "space-1",
    });
    render(<SourceControlPane />);
    await screen.findByText("변경 내용");

    expect(await openedFromBothMenus()).toEqual([
      "space-1",
      expect.objectContaining({
        path: "/srv/tools",
        kind: "ssh",
        sshHostId: "host-a",
        name: "tools",
      }),
    ]);
  });

  it("is not offered in the separate source-control window, which has no Workspace", async () => {
    useStore.setState({ projects: [registered] });
    render(<SourceControlPane ctxOverride={focus} />);
    await screen.findByText("변경 내용");

    expect(await showGitOutputItems()).toEqual([null, null]);
  });
});

describe("before publishing a commit", () => {
  function deferred<T>() {
    let resolve!: (value: T) => void;
    let reject!: (error: Error) => void;
    const promise = new Promise<T>((done, fail) => { resolve = done; reject = fail; });
    return { promise, resolve, reject };
  }

  async function openForcePush() {
    openMenu(repoOverflow());
    fireEvent.click(await screen.findByRole("menuitem", { name: t("scm.actions.pullPush") }));
    fireEvent.click(await screen.findByRole("menuitem", { name: t("scm.actions.forcePush.menu") }));
  }

  it.each(["cancel", "warning", "clean", "failed"])("opens one force dialog before the check finishes (%s)", async (outcome) => {
    const check = deferred<unknown>();
    mocks.gitPushWarning.mockReturnValueOnce(check.promise);
    render(<SourceControlPane ctxOverride={focus} />);
    await screen.findByText("변경 내용");
    await openForcePush();
    const dialog = screen.getByRole("dialog");
    expect(dialog.textContent).toContain("--force-with-lease");
    expect(dialog.textContent).toContain(t("scm.push.checking"));
    const force = t("scm.actions.forcePush.title");
    expect(screen.getByRole("button", { name: force })).toHaveProperty("disabled", true);
    expect(mocks.gitPushWarning).toHaveBeenCalledTimes(1);
    if (outcome === "cancel") {
      fireEvent.click(screen.getByRole("button", { name: t("common.cancel") }));
      expect(screen.queryByRole("dialog")).toBeNull();
    }
    await act(async () => {
      if (outcome === "failed") check.reject(new Error("unavailable"));
      else check.resolve(outcome === "clean" ? null : { visibility: "public", count: 1, commits: ["c".repeat(40)] });
    });
    expect(mocks.gitPushWarning).toHaveBeenCalledTimes(1);
    expect(mocks.gitExec.mock.calls.some(([, args]) => args.includes("push"))).toBe(false);
    if (outcome === "cancel") {
      expect(screen.queryByRole("dialog")).toBeNull();
      return;
    }
    expect(screen.getByRole("dialog")).toBe(dialog);
    expect(dialog.textContent).not.toContain(t("scm.push.checking"));
    if (outcome === "warning") expect(dialog.textContent).toContain("cccccccc");
    const name = outcome === "warning" ? t("scm.push.forceAnyway") : force;
    expect(screen.getByRole("button", { name })).toHaveProperty("disabled", false);
    fireEvent.click(screen.getByRole("button", { name: t("common.cancel") }));
  });

  it("reports the menu push while it checks and while Git sends commits", async () => {
    const check = deferred<null>();
    const sent = deferred<Reply>();
    mocks.gitPushWarning.mockReturnValueOnce(check.promise);
    mocks.gitExec.mockImplementation(async (_, args) => args.includes("push")
      ? sent.promise : { code: 0, stdout: "/repo", stderr: "" });
    render(<SourceControlPane ctxOverride={focus} />);
    await screen.findByText("변경 내용");
    openMenu(repoOverflow());
    fireEvent.click(await screen.findByRole("menuitem", { name: t("scm.actions.push") }));
    const messages = () => shownToasts().map((toast) => toast.text);
    expect(messages()).toContain(t("scm.push.checking"));
    await act(async () => check.resolve(null));
    expect(messages()).not.toContain(t("scm.push.checking"));
    expect(messages()).toContain(t("scm.push.sending"));
    await act(async () => sent.resolve({ code: 0, stdout: "", stderr: "" }));
    expect(messages()).not.toContain(t("scm.push.sending"));
    expect(messages()).toContain(t("scm.actions.done", { action: t("scm.actions.push") }));
  });

  for (const source of ["card", "graph", "menu", "force"]) {
    it.each(["cancel", "push"])(`checks again or cancels from ${source} on %s`, async (choice) => {
      const first = "a".repeat(40);
      const added = "b".repeat(40);
      mocks.gitInfo.mockResolvedValue({ branch: "main", ahead: 1, behind: 0, files: [] });
      mocks.gitPushWarning
        .mockResolvedValueOnce({ visibility: "public", count: 1, commits: [first] })
        .mockResolvedValue({ visibility: "public", count: 2, commits: [added, first] });
      render(<SourceControlPane ctxOverride={focus} />);
      const card = await cardSyncButton();
      const calls = (verb: string) => mocks.gitExec.mock.calls.filter(([, args]) => args.includes(verb));
      const sync = source === "card" || source === "graph";
      if (sync) {
        fireEvent.click(source === "card" ? card : screen.getByRole("button", { name: "변경 내용 동기화" }));
      } else {
        if (source === "force") {
          await openForcePush();
        } else {
          openMenu(repoOverflow());
          fireEvent.click(await screen.findByRole("menuitem", { name: t("scm.actions.push") }));
        }
      }
      const dialog = await screen.findByRole("dialog");
      expect(mocks.gitPushWarning).toHaveBeenCalledWith("/repo", sync ? "sync" : source === "force" ? "forcePush" : "push", null);
      expect(shownToasts().map((toast) => toast.text)).not.toContain(t("scm.push.checking"));
      expect(dialog.textContent).toContain("aaaaaaa");
      expect(dialog.textContent).not.toContain(first);
      if (source === "force") expect(dialog.textContent).toContain("--force-with-lease");
      expect(calls("pull")).toHaveLength(sync ? 1 : 0);
      expect(calls("push")).toHaveLength(0);
      const accept = () => fireEvent.click(screen.getByRole("button", { name: t(source === "force" ? "scm.push.forceAnyway" : "scm.push.anyway") }));
      if (choice === "push") {
        accept();
        await waitFor(() => expect(screen.getByRole("dialog").textContent).toContain("bbbbbbb"));
        expect(calls("push")).toHaveLength(0);
        accept();
        await waitFor(() => expect(calls("push")).toHaveLength(1));
        expect(calls("push")[0][1].includes("--force-with-lease")).toBe(source === "force");
        expect(mocks.gitPushWarning).toHaveBeenCalledTimes(3);
      } else {
        fireEvent.click(screen.getByRole("button", { name: t("common.cancel") }));
        await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
        expect(calls("push")).toHaveLength(0);
        expect(mocks.gitPushWarning).toHaveBeenCalledTimes(1);
      }
      expect(calls("pull")).toHaveLength(sync ? 1 : 0);
    });
  }
});

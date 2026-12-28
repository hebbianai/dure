// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { IDockviewPanelProps } from "dockview-react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DiffPanel, DiffReview } from "@/components/scm/DiffPanel";
import type { DiffReviewPanelParams } from "@/lib/scm/review/diffReviewTarget";
import type { ReviewSnapshotV1, ReviewTargetRecordV1 } from "@/lib/ipc";
import { t } from "@/lib/i18n";
import { DEFAULT_UI_PREFS, useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import { focusByKeyboard } from "@/test/keyboardFocus";
import type { SshHostConfig } from "@/types";

const {
  createDiffReviewTarget,
  diffReviewTarget,
  recordDiffReviewTarget,
  diffReviewSnapshot,
  sshExecOnce,
  deliverAgentPrompt,
} = vi.hoisted(() => ({
  createDiffReviewTarget: vi.fn(),
  diffReviewTarget: vi.fn(),
  recordDiffReviewTarget: vi.fn(),
  diffReviewSnapshot: vi.fn(),
  sshExecOnce: vi.fn(),
  deliverAgentPrompt: vi.fn(),
}));

vi.mock("@/lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/ipc")>()),
  createDiffReviewTarget,
  diffReviewTarget,
  recordDiffReviewTarget,
  diffReviewSnapshot,
  sshExecOnce,
}));

vi.mock("@/lib/agents/agentDelivery", () => ({ deliverAgentPrompt }));

vi.mock("@/lib/scm/review/diffReviewRetention", () => ({
  syncCurrentDiffReviewTargets: vi.fn(),
}));

vi.mock("@/components/workspace/usePaneFirstReveal", () => ({
  usePaneFirstReveal: () => true,
}));

vi.mock("@/components/editor/LazyCodeEditor", () => ({
  LazyCodeEditor: ({ value, fileName }: { value: string; fileName: string }) => (
    <pre data-testid="diff-editor" data-file-name={fileName}>
      {value}
    </pre>
  ),
}));

const target: ReviewTargetRecordV1 = {
  reviewId: "review-fixed",
  sshHostId: null,
  worktreePath: "/repo/.worktrees/feature",
  worktreeGitDir: "/repo/.git/worktrees/feature",
  baseRef: "origin/main",
  baseCommitSha: "a".repeat(40),
  headCommitSha: "b".repeat(40),
  sourceSessionId: "session-1",
  feedbackAgentId: null,
  createdAtMs: 10,
};

function panelProps(
  params: DiffReviewPanelParams,
  updateParameters = vi.fn(),
): IDockviewPanelProps<DiffReviewPanelParams> {
  return {
    params,
    api: {
      id: "diff:session:session-1",
      updateParameters,
    },
  } as unknown as IDockviewPanelProps<DiffReviewPanelParams>;
}

beforeEach(() => {
  vi.clearAllMocks();
  useStore.setState({ agents: [], projects: [], diffComments: {} });
  diffReviewTarget.mockResolvedValue(null);
  createDiffReviewTarget.mockResolvedValue(target);
  // The app's store records the Host's capture as the review's target.
  recordDiffReviewTarget.mockImplementation(
    async ({
      captured,
      sourceSessionId,
      feedbackAgentId,
      ...input
    }: Parameters<typeof import("@/lib/ipc").recordDiffReviewTarget>[0]) => ({
      ...input,
      ...captured,
      sourceSessionId: sourceSessionId ?? null,
      feedbackAgentId: feedbackAgentId ?? null,
      createdAtMs: 10,
    }),
  );
  diffReviewSnapshot.mockResolvedValue({
    target,
    review: {
      worktreePath: target.worktreePath,
      baseRef: target.baseRef,
      mergeBase: target.baseCommitSha,
      files: [],
      diff: "fixed diff",
    },
  });
});

afterEach(() => {
  cleanup();
  useStore.setState({ uiPrefs: { ...DEFAULT_UI_PREFS } });
});

it.each([false, true])("opens the next diff with the last layout and tree (saved split: %s)", async (split) => {
  if (split) useStore.getState().setUiPrefs({ defaultDiffView: "split", defaultDiffFileTree: "hidden" });
  const view = render(<DiffPanel {...panelProps({ reviewId: target.reviewId, cwd: "/repo" })} />);
  const layout = (side: boolean) => screen.getByRole("button", {
    name: t(side ? "panels.diff.inlineView" : "panels.diff.sideBySideView"),
  });
  const tree = (hidden: boolean) => screen.getByRole("button", {
    name: t(hidden ? "panels.diff.fileList.show" : "panels.diff.fileList.hide"),
  });
  fireEvent.click(layout(split));
  fireEvent.click(tree(split));
  expect(useStore.getState().uiPrefs).toMatchObject({
    defaultDiffView: split ? "inline" : "split",
    defaultDiffFileTree: split ? "shown" : "hidden",
  });
  view.unmount();
  render(<DiffPanel {...panelProps({ reviewId: "next", cwd: "/repo" })} />);
  expect(layout(!split)).toBeTruthy();
  expect(tree(!split)).toBeTruthy();
  await waitFor(() => expect(diffReviewSnapshot).toHaveBeenCalled());
});

it.each([false, true])("keeps Work line reviews inline with a local file list (wide split: %s)", async (split) => {
  const wide = {
    defaultDiffView: split ? "split" : "inline",
    defaultDiffFileTree: split ? "hidden" : "shown",
  } as const;
  useStore.getState().setUiPrefs(wide);
  const work = render(<DiffReview params={{ cwd: "/repo" }} reviewId="work" paneId="work" lineAction={() => null} />);
  fireEvent.click(screen.getByRole("button", { name: t("panels.diff.sideBySideView") }));
  fireEvent.click(screen.getByRole("button", { name: t("panels.diff.fileList.hide") }));
  expect(screen.getByRole("button", { name: t("panels.diff.inlineView") })).toBeTruthy();
  expect(screen.getByRole("button", { name: t("panels.diff.fileList.show") })).toBeTruthy();
  expect(useStore.getState().uiPrefs).toMatchObject(wide);
  work.unmount();
  render(<DiffPanel {...panelProps({ reviewId: target.reviewId, cwd: "/repo" })} />);
  expect(screen.getByRole("button", { name: t(split ? "panels.diff.inlineView" : "panels.diff.sideBySideView") })).toBeTruthy();
  expect(screen.getByRole("button", { name: t(split ? "panels.diff.fileList.show" : "panels.diff.fileList.hide") })).toBeTruthy();
  await waitFor(() => expect(diffReviewSnapshot).toHaveBeenCalled());
});

describe("DiffPanel file list", () => {
  const longName = "ProviderCredentialSettingsPage.test.tsx";
  const paths = [
    "src/reset.ts", "src/reset.test.ts", `src/components/settings/${longName}`,
    "src/client/index.ts", "src/server/index.ts", "README.md",
    "src/components/settings/providers/claude/panel.ts",
  ];

  function showFiles() {
    diffReviewSnapshot.mockResolvedValue({
      target,
      review: {
        worktreePath: target.worktreePath,
        baseRef: target.baseRef,
        mergeBase: target.baseCommitSha,
        files: paths.map((path) => ({ path, status: "M", added: 2, deleted: 1 })),
        diff: paths.map((path) => `diff --git a/${path} b/${path}\n@@ -1 +1 @@\n-old\n+${path}`).join("\n"),
      },
    });
    render(<DiffPanel {...panelProps({ reviewId: target.reviewId, cwd: "/repo" })} />);
  }

  it("wraps the whole name separately from its folder, status and counts", async () => {
    showFiles();
    const row = await screen.findByRole("button", { name: `src/components/settings/${longName}` });
    const name = within(row).getByText(longName);
    expect(name.className).toContain("wrap-anywhere");
    expect(name.querySelector("wbr")).toBeTruthy();
    expect(within(row).getByText("src/components/settings").className).toContain("text-muted-foreground");
    expect(within(row).getByText("M")).toBeTruthy();
    expect(within(row).getByText("+2 −1")).toBeTruthy();
    for (const file of ["reset.ts", "reset.test.ts"]) {
      expect(within(screen.getByRole("button", { name: `src/${file}` })).getByText(file)).toBeTruthy();
    }
  });

  it("distinguishes equal names by folder and selects the matching patch", async () => {
    showFiles();
    await screen.findByTestId("diff-editor");
    for (const folder of ["src/client", "src/server"]) {
      const path = `${folder}/index.ts`;
      const row = screen.getByRole("button", { name: path });
      expect(within(row).getByText("index.ts")).toBeTruthy();
      expect(within(row).getByText(folder)).toBeTruthy();
      fireEvent.click(row);
      expect(screen.getByTestId("diff-editor").textContent).toContain(`+${path}`);
    }
  });

  it("shortens a long folder from the front, where paths are alike", async () => {
    showFiles();
    const row = await screen.findByRole("button", { name: "src/components/settings/providers/claude/panel.ts" });
    expect(within(row).getByText("…/settings/providers/claude")).toBeTruthy();
  });

  it("leaves a root file without a folder or a slash", async () => {
    showFiles();
    const row = await screen.findByRole("button", { name: "README.md" });
    const name = within(row).getByText("README.md", { selector: ".wrap-anywhere" });
    expect(name.parentElement?.textContent).toBe("README.md");
    expect(within(row).getByText("M")).toBeTruthy();
    expect(within(row).getByText("+2 −1")).toBeTruthy();
  });

  it("keeps the resizable wide list before the diff and the full worktree on hover", async ({ onTestFinished }) => {
    const room = vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(1100);
    onTestFinished(() => room.mockRestore());
    showFiles();
    const row = await screen.findByRole("button", { name: "src/reset.ts" });
    const divider = screen.getByRole("separator", { name: t("panels.diff.fileList.resize") });
    expect(divider.getAttribute("aria-valuemax")).toBe("550");
    expect(within(row).getByText("reset.ts")).toBeTruthy();
    expect(row.compareDocumentPosition(screen.getByTestId("diff-editor")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    const folder = screen.getByLabelText(target.worktreePath);
    fireEvent.pointerMove(folder, { pointerType: "mouse" });
    expect((await screen.findByRole("tooltip")).textContent).toBe(target.worktreePath);
  });
});

describe("DiffPanel durable target", () => {
  it.each(["report.ts", "report.ts "])("selects the exact patch for filename %j", async (selectedPath) => {
    const paths = ["report.ts", "report.ts "];
    const patches = paths.map((path, index) => [
      `diff --git a/${path} b/${path}`,
      `--- a/${path}${index ? "\t" : ""}`,
      `+++ b/${path}${index ? "\t" : ""}`,
      "@@ -1 +1 @@",
      "-old",
      `+change for file ${index}`,
    ].join("\n"));
    diffReviewSnapshot.mockResolvedValue({
      target,
      review: {
        worktreePath: target.worktreePath,
        baseRef: target.baseRef,
        mergeBase: target.baseCommitSha,
        files: paths.map((path) => ({ path, status: "M", added: 1, deleted: 1 })),
        diff: patches.join("\n"),
      },
    });
    render(<DiffPanel {...panelProps({ reviewId: target.reviewId, cwd: "/repo" })} />);
    fireEvent.click(await screen.findByLabelText(selectedPath, { normalizer: (value) => value }));
    expect(screen.getByTestId("diff-editor").textContent).toBe(patches[paths.indexOf(selectedPath)]);
  });

  // Raw paths and quoted spellings observed with git -c core.quotepath=false diff.
  const quotedPaths = [
    ["tab\tname.ts", String.raw`tab\tname.ts`],
    ["tab\\tname.ts", String.raw`tab\\tname.ts`],
    ["line\nname.ts", String.raw`line\nname.ts`],
    ["line\\nname.ts", String.raw`line\\nname.ts`],
    ["한글\t끝\n.ts", String.raw`한글\t끝\n.ts`],
    ["tail.ts\t", String.raw`tail.ts\t`],
    ["tail.ts\n", String.raw`tail.ts\n`],
  ];
  it.each(quotedPaths)("selects the exact patch for Git-quoted filename %j", async (selectedPath) => {
    const patches = quotedPaths.map(([, quotedPath], index) => [
      `diff --git "a/${quotedPath}" "b/${quotedPath}"`,
      `--- "a/${quotedPath}"`,
      `+++ "b/${quotedPath}"`,
      "@@ -1 +1 @@",
      "-old",
      `+change for quoted file ${index}`,
    ].join("\n"));
    diffReviewSnapshot.mockResolvedValue({
      target,
      review: {
        worktreePath: target.worktreePath,
        baseRef: target.baseRef,
        mergeBase: target.baseCommitSha,
        files: quotedPaths.map(([path]) => ({ path, status: "M", added: 1, deleted: 1 })),
        diff: patches.join("\n"),
      },
    });
    render(<DiffPanel {...panelProps({ reviewId: target.reviewId, cwd: "/repo" })} />);
    fireEvent.click(await screen.findByLabelText(selectedPath, { normalizer: (value) => value }));
    const index = quotedPaths.findIndex(([path]) => path === selectedPath);
    expect(screen.getByTestId("diff-editor").textContent).toBe(patches[index]);
  });

  it("selects a rename whose actual destination starts with b/", async () => {
    diffReviewSnapshot.mockResolvedValue({ target, review: {
      worktreePath: target.worktreePath, baseRef: target.baseRef, mergeBase: target.baseCommitSha,
      files: [{ path: "b/new.ts", oldPath: "old.ts", status: "R", added: 0, deleted: 0, binary: false }],
      diff: "diff --git a/old.ts b/b/new.ts\nsimilarity index 100%\nrename from old.ts\nrename to b/new.ts",
    } });
    render(<DiffPanel {...panelProps({ reviewId: target.reviewId, cwd: "/repo" })} />);
    const row = await screen.findByRole("button", { name: /b\/new\.ts/ });
    expect(within(row).getByText("new.ts")).toBeTruthy();
    expect(within(row).getByText("b")).toBeTruthy();
    focusByKeyboard(row);
    expect((await screen.findByRole("tooltip")).textContent).toBe("old.ts → b/new.ts");
    fireEvent.click(row);
    expect(screen.getByTestId("diff-editor").textContent).toContain("rename to b/new.ts");
  });
  it("keeps one complete latest snapshot across overlapping refreshes, and never a stale one", async () => {
    const snapshot = (name: string): ReviewSnapshotV1 => ({
      target: { ...target, worktreePath: `/repo/${name}`, headCommitSha: name.repeat(40) },
      review: { worktreePath: `/repo/${name}`, baseRef: name, mergeBase: name.repeat(40),
        files: [{ path: `${name}.ts`, oldPath: null, status: "M", added: 1, deleted: 1 }],
        diff: `diff --git a/${name}.ts b/${name}.ts\n@@ -1 +1 @@\n-old\n+${name}`, },
    });
    diffReviewSnapshot.mockResolvedValueOnce(snapshot("a"));
    render(<DiffPanel {...panelProps({ reviewId: target.reviewId, cwd: "/repo" })} />);
    fireEvent.click(await screen.findByRole("button", { name: /a\.ts/ }));
    let finishOld!: (value: ReviewSnapshotV1) => void;
    diffReviewSnapshot.mockReturnValueOnce(new Promise((resolve) => { finishOld = resolve; })).mockResolvedValueOnce(snapshot("b"));
    fireEvent.click(screen.getByRole("button", { name: t("common.refresh") }));
    await waitFor(() => expect(diffReviewSnapshot).toHaveBeenCalledTimes(2));
    fireEvent.click(screen.getByRole("button", { name: t("common.refresh") }));
    await screen.findByRole("button", { name: /b\.ts/ });
    await act(async () => { finishOld(snapshot("old")); });
    expect(screen.getByLabelText("/repo/b")).toBeTruthy();
    expect(screen.getByTestId("diff-editor").dataset.fileName).toBe("review.diff");
    expect(screen.getByTestId("diff-editor").textContent).toContain("+b");
    expect(screen.queryByRole("button", { name: /old\.ts/ })).toBeNull();
    // A read that failed is not answered by the last one that worked: the
    // reason takes the diff's place until a read succeeds again.
    diffReviewSnapshot.mockRejectedValueOnce(new Error("read denied"));
    fireEvent.click(screen.getAllByRole("button", { name: t("common.refresh") })[0]);
    const alert = await screen.findByRole("alert");
    // An unnamed refusal leads with our sentence; the backend's words follow.
    expect(alert.textContent).toContain(t("scm.gitRead.failed"));
    expect(alert.textContent).toContain("read denied");
    expect(screen.queryByTestId("diff-editor")).toBeNull();
    expect(screen.queryByRole("button", { name: /b\.ts/ })).toBeNull();
    // Nor does the branch line stay behind as a bare "…" with its toggles:
    // the refusal carries the one Refresh, and the line returns with the
    // next read that succeeds.
    expect(screen.queryByLabelText("/repo/b")).toBeNull();
    expect(screen.queryByText("…")).toBeNull();
    expect(screen.getAllByRole("button", { name: t("common.refresh") })).toHaveLength(1);
    diffReviewSnapshot.mockResolvedValueOnce(snapshot("c"));
    fireEvent.click(screen.getByRole("button", { name: t("common.refresh") }));
    expect((await screen.findByTestId("diff-editor")).textContent).toContain("+c");
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByLabelText("/repo/c")).toBeTruthy();
    expect(screen.getByText(`c @ ${"c".repeat(8)} → ${"c".repeat(8)}`)).toBeTruthy();
  });

  it("names a folder that is not a repository without git's own words", async () => {
    diffReviewSnapshot.mockRejectedValueOnce("The review worktree is unavailable: git_read:not_versioned");
    render(<DiffPanel {...panelProps({ reviewId: target.reviewId, cwd: "/repo" })} />);

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain(t("scm.gitRead.notVersioned"));
    expect(alert.textContent).not.toContain("git_read:");
    expect(alert.textContent).not.toContain("unavailable");
  });

  it("says in place that a diff is too large rather than showing an empty or cut one", async () => {
    diffReviewSnapshot.mockRejectedValueOnce("git_read:output_too_large");
    render(<DiffPanel {...panelProps({ reviewId: target.reviewId, cwd: "/repo" })} />);

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain(t("scm.gitRead.outputTooLarge"));
    expect(screen.queryByTestId("diff-editor")).toBeNull();
    // No totals and no file list: "+0 −0" and an empty list read as "no changes".
    expect(screen.queryByText("+0")).toBeNull();
    expect(screen.queryByRole("button", { name: t("panels.diff.allFiles", { n: 0 }) })).toBeNull();
  });
  it("keeps a standalone legacy pane usable when its host cannot persist parameters", async () => {
    render(
      <DiffPanel
        {...({
          params: { agentId: "agent-1" },
          api: { id: "diff-window:agent-1" },
        } as unknown as IDockviewPanelProps<DiffReviewPanelParams>)}
      />,
    );

    await waitFor(() => expect(diffReviewSnapshot).toHaveBeenCalledOnce());
    expect(screen.getByText("fixed diff")).toBeTruthy();
  });

  it("loads a restored pane by its durable review id", async () => {
    render(
      <DiffPanel
        {...panelProps({
          reviewId: target.reviewId,
          cwd: "/repo/subdir",
          sessionId: "session-1",
        })}
      />,
    );

    await waitFor(() => expect(diffReviewSnapshot).toHaveBeenCalledWith(target.reviewId));
    expect(createDiffReviewTarget).toHaveBeenCalledWith({
      reviewId: target.reviewId,
      path: "/repo/subdir",
      sourceSessionId: "session-1",
      feedbackAgentId: undefined,
    });
    expect(screen.getByText("fixed diff")).toBeTruthy();
    expect(screen.getByLabelText(target.worktreePath)).toBeTruthy();
  });

  it("adds one stable review id to a legacy cwd-only pane before creation", async () => {
    const updateParameters = vi.fn();
    render(
      <DiffPanel
        {...panelProps(
          {
            cwd: "/repo/subdir",
            sessionId: "session-1",
          },
          updateParameters,
        )}
      />,
    );

    await waitFor(() => expect(createDiffReviewTarget).toHaveBeenCalledOnce());
    const createdId = createDiffReviewTarget.mock.calls[0]?.[0].reviewId;
    expect(createdId).toMatch(/^review-/);
    expect(updateParameters).toHaveBeenCalledWith({
      cwd: "/repo/subdir",
      sessionId: "session-1",
      reviewId: createdId,
    });
  });

  it("uses the selected file path for syntax highlighting", async () => {
    diffReviewSnapshot.mockResolvedValue({
      target,
      review: {
        worktreePath: target.worktreePath,
        baseRef: target.baseRef,
        mergeBase: target.baseCommitSha,
        files: [
          {
            path: "src/example.ts",
            status: "M",
            added: 1,
            deleted: 1,
            binary: false,
          },
          {
            path: "assets/example.bin",
            status: "M",
            added: 0,
            deleted: 0,
            binary: true,
          },
        ],
        diff: [
          "diff --git a/src/example.ts b/src/example.ts",
          "--- a/src/example.ts",
          "+++ b/src/example.ts",
          "@@ -1 +1 @@",
          "-const before = true;",
          "+const after = true;",
          "diff --git a/assets/example.bin b/assets/example.bin",
          "Binary files a/assets/example.bin and b/assets/example.bin differ",
        ].join("\n"),
      },
    });

    const view = render(
      <DiffPanel
        {...panelProps({
          reviewId: target.reviewId,
          cwd: "/repo/subdir",
          sessionId: "session-1",
        })}
      />,
    );

    const editor = await view.findByTestId("diff-editor");
    expect(editor.dataset.fileName).toBe("review.diff");

    fireEvent.click(await view.findByRole("button", { name: /src\/example\.ts/ }));

    expect(editor.dataset.fileName).toBe("src/example.ts");
    expect(editor.textContent).toContain("+const after = true;");

    // diffDocument 모드에서 fileName은 fallback 언어 힌트일 뿐이다 — 언어를
    // 모르는 파일도 경로를 그대로 넘기고, 오버레이가 강조를 생략한다.
    fireEvent.click(view.getByRole("button", { name: /assets\/example\.bin/ }));

    expect(editor.dataset.fileName).toBe("assets/example.bin");

    fireEvent.click(view.getByRole("button", { name: "전체 파일 (2)" }));

    expect(editor.dataset.fileName).toBe("review.diff");
  });
});

describe("DiffPanel on an SSH Host", () => {
  const base = "c".repeat(40);
  const head = "d".repeat(40);
  const patch = [
    "diff --git a/src/app.ts b/src/app.ts",
    "--- a/src/app.ts",
    "+++ b/src/app.ts",
    "@@ -1 +1 @@",
    "-old",
    "+new",
    "",
  ].join("\n");

  beforeEach(() => {
    useStore.setState({
      agents: [
        agentFixture({ id: "agent-ssh", projectId: "project-ssh", worktreePath: "/srv/work/feature" }),
      ],
      projects: [
        { id: "project-ssh", name: "Remote", path: "/srv/work", kind: "ssh", sshHostId: "host-a", isRepo: true },
      ],
      sshHosts: [{ id: "host-a", name: "Build box" } as SshHostConfig],
    });
    // The Host's answers, in the remote scripts' framing.
    sshExecOnce.mockImplementation(async (_opts: unknown, command: string) => ({
      stdout: command.includes("dure-diff-review-target")
        ? `@target 5\n/srv/work/feature\0/srv/work/.git/worktrees/feature\0origin/main\0${base}\0${head}\0`
        : `@files 3\n:100644 100644 aaa bbb M\0src/app.ts\0${"1\t1\tsrc/app.ts"}\0@diff 6\n${patch}`,
      stderr: "",
      code: 0,
    }));
  });

  it("reads the diff on the Host and sends a line comment to the agent", async () => {
    render(<DiffPanel {...panelProps({ agentId: "agent-ssh", reviewId: "review-ssh-panel" })} />);

    fireEvent.click(await screen.findByRole("button", { name: "src/app.ts" }));
    expect((await screen.findByTestId("diff-editor")).textContent).toContain("+new");
    expect(screen.getByText(`origin/main @ ${base.slice(0, 8)} → ${head.slice(0, 8)}`)).toBeTruthy();
    expect(createDiffReviewTarget).not.toHaveBeenCalled();
    expect(diffReviewSnapshot).not.toHaveBeenCalled();
    expect(sshExecOnce).toHaveBeenCalledWith(
      expect.anything(),
      expect.stringContaining(" dure-diff-review '/srv/work/feature' "),
      "git_read",
    );

    fireEvent.change(screen.getByRole("textbox"), { target: { value: "Keep the old name" } });
    fireEvent.click(screen.getByRole("button", { name: t("panels.diff.comments.addAtLine", { n: 1 }) }));
    fireEvent.click(screen.getByRole("button", { name: t("panels.diff.comments.send", { n: 1 }) }));

    await waitFor(() => expect(deliverAgentPrompt).toHaveBeenCalledOnce());
    const [agent, text] = deliverAgentPrompt.mock.calls[0] ?? [];
    expect(agent).toMatchObject({ id: "agent-ssh" });
    expect(text).toContain("src/app.ts");
    expect(text).toContain("Keep the old name");
  });

  it("reads a standalone terminal's folder on its own Host, read-only", async () => {
    render(
      <DiffPanel
        {...panelProps({
          cwd: "/srv/work/feature/src",
          hostId: "host-a",
          sessionId: "shell-1",
          reviewId: "review-ssh-standalone",
        })}
      />,
    );

    fireEvent.click(await screen.findByRole("button", { name: "src/app.ts" }));
    expect((await screen.findByTestId("diff-editor")).textContent).toContain("+new");
    expect(sshExecOnce).toHaveBeenCalledWith(
      expect.anything(),
      expect.stringContaining(" dure-diff-review-target '/srv/work/feature/src'"),
      "git_read",
    );
    expect(recordDiffReviewTarget).toHaveBeenCalledWith(
      expect.objectContaining({
        reviewId: "review-ssh-standalone",
        sshHostId: "host-a",
        sourceSessionId: "shell-1",
        feedbackAgentId: undefined,
      }),
    );
    expect(createDiffReviewTarget).not.toHaveBeenCalled();
    expect(diffReviewSnapshot).not.toHaveBeenCalled();
    // No Agent receives comments from a plain terminal's review.
    expect(screen.queryByRole("textbox")).toBeNull();
  });

  it("says the Host could not be reached instead of an empty diff", async () => {
    sshExecOnce.mockRejectedValue("ssh connect: Connection refused");
    render(<DiffPanel {...panelProps({ agentId: "agent-ssh", reviewId: "review-ssh-down" })} />);

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain(t("scm.hostUnreachable", { host: "Build box" }));
    expect(screen.queryByTestId("diff-editor")).toBeNull();
  });
});

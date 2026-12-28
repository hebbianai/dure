// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { StrictMode } from "react";
import type { IDockviewPanelProps } from "dockview-react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  hostToOpts: vi.fn(() => ({ host: "example.com", user: "dev" })),
  sshReadFile: vi.fn(),
  sshWriteFile: vi.fn(),
  revealedLine: vi.fn(),
  copy: vi.fn(async (_text: string) => {}),
  /** The unsaved edits kept on disk. */
  drafts: new Map<string, FileDraft>(),
  /** What a write of an unsaved edit waits for before it lands. */
  draftWriteHeld: Promise.resolve(),
}));

vi.mock("@/lib/ipc", () => ({
  findFileCandidates: vi.fn(async () => []),
  hostToOpts: mocks.hostToOpts,
  readFile: vi.fn(),
  sshFindFileCandidates: vi.fn(async () => []),
  sshReadFile: mocks.sshReadFile,
  sshWriteFile: mocks.sshWriteFile,
  writeFile: vi.fn(),
}));
vi.mock("@/lib/ipc/fileDrafts", () => ({
  readFileDraft: async (key: string) => mocks.drafts.get(key) ?? null,
  writeFileDraft: async (key: string, draft: FileDraft) => {
    await mocks.draftWriteHeld;
    mocks.drafts.set(key, draft);
  },
  removeFileDraft: async (key: string) => void mocks.drafts.delete(key),
}));
vi.mock("@/components/editor/LazyCodeEditor", async () => {
  const { useEffect } = await import("react");
  return {
    LazyCodeEditor: (props: {
      value: string;
      readOnly?: boolean;
      minimap?: boolean;
      onChange?: (value: string) => void;
      onSave?: () => void;
      reveal?: { id: number; line: number };
      onRevealed?: (id: number) => void;
    }) => {
      const { reveal, onRevealed } = props;
      useEffect(() => {
        if (!reveal) return;
        mocks.revealedLine(reveal.line);
        onRevealed?.(reveal.id);
      }, [reveal, onRevealed]);
      return (
        <textarea
          aria-label="code editor"
          data-minimap={props.minimap}
          value={props.value}
          readOnly={props.readOnly}
          onChange={(event) => props.onChange?.(event.target.value)}
          onKeyDown={(event) => {
            if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "s") {
              props.onSave?.();
            }
          }}
        />
      );
    },
  };
});
vi.mock("@/lib/workspace/performance/workspacePerformance", () => ({
  workspacePerformance: { beginPaneOpen: vi.fn(), markPaneReady: vi.fn() },
}));
vi.mock("@tauri-apps/plugin-opener", () => ({ openPath: vi.fn(), openUrl: vi.fn() }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: mocks.copy }));
vi.mock("@/lib/ipc/core", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/ipc/core")>()),
  convertFileSrc: (token: string, scheme: string) => `${scheme}://localhost/${token}`,
}));
vi.mock("@/lib/toast", () => ({ showErrorToast: vi.fn(), showToast: vi.fn() }));

import {
  FileViewerPanel,
  type FileViewerParams,
} from "@/components/files/FileViewerPanel";
import { DEFAULT_UI_PREFS, useStore } from "@/store";
import type { SshHostConfig } from "@/types";
import type { FileDraft } from "@/lib/ipc/fileDrafts";
import { sha256Hex } from "@/lib/platform/sha256";
import { readFile, writeFile, findFileCandidates, type FileContent } from "@/lib/ipc";
import { t } from "@/lib/i18n";
import { publishFileDeletion } from "@/lib/files/fileDeletionEvents";
import { FileDocumentIOContext } from "@/components/files/fileDocumentIOContext";
import { fileDraftsSettled } from "@/lib/files/fileDocument";
import { fileDocumentIO } from "@/lib/files/fileDocumentIO";
import { readFileReveal, requestFileReveal } from "@/lib/files/fileReveal";
import { openUrl } from "@tauri-apps/plugin-opener";

function panelProps(params: FileViewerParams): IDockviewPanelProps<FileViewerParams> {
  return {
    params,
    api: { id: "file:ssh", setTitle: vi.fn() },
  } as unknown as IDockviewPanelProps<FileViewerParams>;
}

beforeEach(() => {
  vi.clearAllMocks();
  const host: SshHostConfig = {
    id: "ssh-1",
    name: "remote",
    host: "example.com",
    port: 22,
    user: "dev",
    auth: "auto",
  };
  mocks.drafts.clear();
  useStore.setState((state) => ({ sshHosts: [host], uiPrefs: { ...state.uiPrefs, autoSaveFiles: false } }));
  mocks.sshReadFile.mockResolvedValue({
    name: "notes.txt",
    path: "/srv/repo/notes.txt",
    kind: "text",
    content: "before",
    size: 6,
    truncated: false,
  });
  mocks.sshWriteFile.mockResolvedValue(5);
});

afterEach(async () => {
  cleanup();
  vi.useRealTimers();
  // Closing writes the unsaved edit a little later. The next test puts its own
  // copy in the store directly, not in turn, so nothing may still be on its way.
  await fileDraftsSettled();
});

async function keepDraft(key: string, content: string, startedFrom: string) {
  mocks.drafts.set(key, { content, base: await sha256Hex(new TextEncoder().encode(startedFrom)), token: "earlier" });
}

describe("an unsaved edit of a file that changed on disk meanwhile (#4123)", () => {
  async function open() {
    vi.mocked(readFile).mockResolvedValue(textFile("/repo/a.ts", "theirs"));
    await keepDraft("local::/repo/a.ts", "mine", "older");
    render(<FileViewerPanel {...panelProps({ path: "/repo/a.ts", source: "local" })} />);
    const text = async (name: string) =>
      (within(await screen.findByRole("region", { name })).getByRole("textbox") as HTMLTextAreaElement).value;
    expect(await text(t("panels.fileViewer.diskVersion"))).toBe("theirs");
    expect(await text(t("panels.fileViewer.editVersion"))).toBe("mine");
    expect(screen.queryByRole("button", { name: t("common.save") })).toBeNull();
  }

  it("goes on with the person's edit, which still has to be saved", async () => {
    await open();
    fireEvent.click(screen.getByRole("button", { name: t("panels.fileViewer.keepEditVersion") }));
    expect(editor().value).toBe("mine");
    expect(writeFile).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: t("common.save") })).toBeTruthy();
  });

  it("opens both at the first line that differs, whatever the line endings", async () => {
    vi.mocked(readFile).mockResolvedValue(textFile("/repo/a.ts", "same\r\nsame\r\ntheirs\r\n"));
    await keepDraft("local::/repo/a.ts", "same\nsame\nmine\n", "older");
    render(<FileViewerPanel {...panelProps({ path: "/repo/a.ts", source: "local" })} />);
    await screen.findByText(t("panels.fileViewer.diskChanged"));
    expect(mocks.revealedLine.mock.calls).toEqual([[3], [3]]);
  });

  it("keeps the edit when the file is read again before the choice", async () => {
    await open();
    vi.mocked(readFile).mockResolvedValue(textFile("/repo/a.ts", "theirs, later"));
    fireEvent.click(screen.getByRole("button", { name: t("common.refresh") }));
    expect(await screen.findByDisplayValue("theirs, later")).toBeTruthy();
    expect(screen.getByDisplayValue("mine")).toBeTruthy();
    expect(mocks.drafts.get("local::/repo/a.ts")?.content).toBe("mine");
  });

  it("uses the file on disk and lets go of the edit", async () => {
    await open();
    fireEvent.click(screen.getByRole("button", { name: t("panels.fileViewer.useDiskVersion") }));
    expect(editor().value).toBe("theirs");
    await waitFor(() => expect(mocks.drafts.size).toBe(0));
    expect(writeFile).not.toHaveBeenCalled();
  });
});

describe("FileViewerPanel SSH editing", () => {
  it("edits and saves through host options without a live SSH terminal", async () => {
    render(
      <FileViewerPanel
        {...panelProps({
          path: "/srv/repo/notes.txt",
          source: "ssh",
          hostId: "ssh-1",
        })}
      />,
    );

    const editor = await screen.findByRole("textbox", { name: "code editor" });
    expect((editor as HTMLTextAreaElement).value).toBe("before");
    fireEvent.change(editor, { target: { value: "after" } });
    fireEvent.click(await screen.findByText("저장"));

    await waitFor(() =>
      expect(mocks.sshWriteFile).toHaveBeenCalledWith({
        id: undefined,
        connectOpts: { host: "example.com", user: "dev" },
        path: "/srv/repo/notes.txt",
        content: "after",
      }),
    );
    expect(mocks.hostToOpts).toHaveBeenCalled();
  });

  it("cancels an open draft when the remote tree deletes that exact file", async () => {
    render(
      <FileViewerPanel
        {...panelProps({
          path: "/srv/repo/notes.txt",
          source: "ssh",
          hostId: "ssh-1",
        })}
      />,
    );
    const editor = await screen.findByRole("textbox", { name: "code editor" });
    fireEvent.change(editor, { target: { value: "unsaved" } });

    act(() =>
      publishFileDeletion({
        source: "ssh",
        hostId: "ssh-1",
        path: "/srv/repo/notes.txt",
        isDirectory: false,
      }),
    );

    expect(await screen.findByText("파일이 원격 서버에서 삭제되었습니다")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "저장" })).toBeNull();
    expect(mocks.sshWriteFile).not.toHaveBeenCalled();
  });
});


function textFile(path: string, content: string): FileContent {
  return { path, name: path.split("/").pop()!, kind: "text", content, size: content.length, truncated: false };
}
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<T>((done, fail) => { resolve = done; reject = fail; });
  return { promise, resolve, reject };
}
const editor = () => screen.getByRole("textbox", { name: "code editor" }) as HTMLTextAreaElement;

it("changes the document when path props change and retains each path's own draft", async () => {
  vi.mocked(readFile).mockImplementation(async (path) => textFile(path, path));
  const view = render(<FileViewerPanel {...panelProps({ path: "/one.txt", source: "local" })} />);
  await screen.findByRole("textbox", { name: "code editor" });
  fireEvent.change(editor(), { target: { value: "draft one" } });
  view.rerender(<FileViewerPanel {...panelProps({ path: "/two.txt", source: "local" })} />);
  await waitFor(() => expect(editor().value).toBe("/two.txt"));
  await waitFor(() => expect(mocks.drafts.get("local::/one.txt")?.content).toBe("draft one"));
  fireEvent.change(editor(), { target: { value: "draft two" } });
  view.rerender(<FileViewerPanel {...panelProps({ path: "/one.txt", source: "local" })} />);
  await waitFor(() => expect(editor().value).toBe("draft one"));
  await waitFor(() => expect(mocks.drafts.get("local::/two.txt")?.content).toBe("draft two"));
});

it("shows an edit once when its file is opened again while the edit is still being written (#4255)", async () => {
  vi.mocked(readFile).mockResolvedValue(textFile("/one.txt", "disk"));
  const held = deferred<void>();
  mocks.draftWriteHeld = held.promise;
  try {
    const closing = render(<FileViewerPanel {...panelProps({ path: "/one.txt", source: "local" })} />);
    fireEvent.change(await screen.findByRole("textbox", { name: "code editor" }), { target: { value: "unsaved" } });
    closing.unmount();
    render(<FileViewerPanel {...panelProps({ path: "/one.txt", source: "local" })} />);
    await settle();
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(mocks.drafts.size).toBe(0);
  } finally {
    // The clean-up after a test waits for every write.
    await act(async () => held.resolve());
  }
  await screen.findByRole("textbox", { name: "code editor" });
  expect(editor().value).toBe("unsaved");
  expect(screen.queryByText(t("panels.fileViewer.diskChanged"))).toBeNull();
});

it("says in one sentence, in place, that a file opened from a path is gone", async () => {
  vi.mocked(readFile).mockRejectedValue(new Error("No such file or directory (os error 2)"));
  render(<FileViewerPanel {...panelProps({ path: "/repo/briefs/review.md", source: "local" })} />);
  expect(await screen.findByText(t("panels.fileViewer.fileGone"))).toBeTruthy();
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(screen.queryByRole("alertdialog")).toBeNull();
});

it.each(["read", "candidates"])("ignores an old %s response after the execution target changes", async (kind) => {
  const pending = deferred<FileContent>();
  const candidates = deferred<string[]>();
  vi.mocked(readFile).mockReturnValue(pending.promise);
  vi.mocked(findFileCandidates).mockReturnValue(candidates.promise);
  const view = render(<FileViewerPanel {...panelProps({ path: "/notes.txt", source: "local" })} />);
  await waitFor(() => expect(readFile).toHaveBeenCalled());
  if (kind === "candidates") {
    await act(async () => pending.reject(new Error("No such file")));
    expect(findFileCandidates).toHaveBeenCalledWith("/notes.txt");
  }
  view.rerender(<FileViewerPanel {...panelProps({ path: "/notes.txt", source: "ssh", hostId: "ssh-1" })} />);
  await screen.findByRole("textbox", { name: "code editor" });
  expect(editor().value).toBe("before");
  await act(async () => {
    if (kind === "read") pending.resolve(textFile("/notes.txt", "old local content"));
    else candidates.resolve(["/old-a.txt", "/old-b.txt"]);
  });
  expect(editor().value).toBe("before");
  expect(screen.queryByText("/old-a.txt")).toBeNull();
});

it("does not let an old save replace the next document", async () => {
  const pending = deferred<number>();
  vi.mocked(readFile).mockResolvedValue(textFile("/notes.txt", "local"));
  vi.mocked(writeFile).mockReturnValue(pending.promise);
  const view = render(<FileViewerPanel {...panelProps({ path: "/notes.txt", source: "local" })} />);
  await screen.findByRole("textbox", { name: "code editor" });
  fireEvent.change(editor(), { target: { value: "local edit" } });
  fireEvent.keyDown(editor(), { key: "s", ctrlKey: true });
  await settle();
  expect(writeFile).toHaveBeenCalledWith("/notes.txt", "local edit");
  view.rerender(<FileViewerPanel {...panelProps({ path: "/notes.txt", source: "ssh", hostId: "ssh-1" })} />);
  await waitFor(() => expect(editor().value).toBe("before"));
  await act(async () => pending.resolve(10));
  expect(editor().value).toBe("before");
});

it("retains text typed during a write and reverts to the confirmed saved baseline", async () => {
  const pending = deferred<number>();
  mocks.sshWriteFile.mockReturnValue(pending.promise);
  render(<FileViewerPanel {...panelProps({ path: "/notes.txt", source: "ssh", hostId: "ssh-1" })} />);
  await screen.findByRole("textbox", { name: "code editor" });
  fireEvent.change(editor(), { target: { value: "first edit" } });
  fireEvent.keyDown(editor(), { key: "s", ctrlKey: true });
  fireEvent.change(editor(), { target: { value: "second edit" } });
  await act(async () => pending.resolve(10));
  expect(editor().value).toBe("second edit");
  fireEvent.click(screen.getByRole("button", { name: t("panels.fileViewer.revert") }));
  expect(editor().value).toBe("first edit");
});


async function settle() { await act(async () => {}); }
/** The editor, once the file is read. `findByRole` can't wait under fake timers. */
function shownEditor() {
  return vi.waitFor(async () => {
    await settle();
    return editor();
  });
}
function autoSave(enabled: boolean, delay = 200) {
  act(() => useStore.setState((state) => ({ uiPrefs: { ...state.uiPrefs, autoSaveFiles: enabled, autoSaveDelayMs: delay } })));
}

it.each([undefined, 200, 60000])("saves one second after editing regardless of the old delay (%s)", async (delay) => {
  vi.useFakeTimers();
  const uiPrefs = delay === undefined ? DEFAULT_UI_PREFS : { ...DEFAULT_UI_PREFS, minimap: false, autoSaveDelayMs: delay };
  useStore.setState({ uiPrefs: { ...uiPrefs, autoSaveFiles: true } });
  render(<FileViewerPanel {...panelProps({ path: "/notes.txt", source: "ssh", hostId: "ssh-1" })} />);
  const field = await shownEditor();
  expect(field.dataset.minimap).toBe(String(delay === undefined));
  fireEvent.change(field, { target: { value: "first" } });
  await act(async () => vi.advanceTimersByTimeAsync(999));
  expect(mocks.sshWriteFile).not.toHaveBeenCalled();
  await act(async () => vi.advanceTimersByTimeAsync(1));
  expect(mocks.sshWriteFile).toHaveBeenCalledTimes(1);
});

it("disabling autosave after StrictMode replay cancels rather than flushes the pending edit", async () => {
  vi.useFakeTimers();
  autoSave(true);
  render(<StrictMode><FileViewerPanel {...panelProps({ path: "/notes.txt", source: "ssh", hostId: "ssh-1" })} /></StrictMode>);
  fireEvent.change(await shownEditor(), { target: { value: "pending edit" } });
  autoSave(false);
  await act(async () => vi.advanceTimersByTimeAsync(1000));
  expect(mocks.sshWriteFile).not.toHaveBeenCalled();
  expect(editor().value).toBe("pending edit");
});

it("flushes the latest edit after an in-flight autosave finishes on close", async () => {
  vi.useFakeTimers();
  autoSave(true);
  const pending = deferred<number>();
  mocks.sshWriteFile.mockReturnValueOnce(pending.promise).mockResolvedValue(20);
  const view = render(<FileViewerPanel {...panelProps({ path: "/notes.txt", source: "ssh", hostId: "ssh-1" })} />);
  fireEvent.change(await shownEditor(), { target: { value: "first" } });
  await act(async () => vi.advanceTimersByTimeAsync(1000));
  expect(mocks.sshWriteFile).toHaveBeenCalledTimes(1);
  fireEvent.change(editor(), { target: { value: "last edit before close" } });
  view.unmount();
  // The server has the first save now.
  mocks.sshReadFile.mockResolvedValue({ ...(await mocks.sshReadFile.mock.results[0].value), content: "first" });
  await act(async () => pending.resolve(5));
  // The save line takes real time for its digests.
  await vi.waitFor(() => expect(mocks.sshWriteFile).toHaveBeenCalledTimes(2));
  expect(mocks.sshWriteFile).toHaveBeenLastCalledWith(expect.objectContaining({ path: "/notes.txt", content: "last edit before close" }));
  await vi.waitFor(() => expect(mocks.drafts.has("ssh:ssh-1:/notes.txt")).toBe(false));
});

it("keeps a deleted remote document closed when its earlier save completes", async () => {
  const pending = deferred<number>();
  mocks.sshWriteFile.mockReturnValue(pending.promise);
  render(<FileViewerPanel {...panelProps({ path: "/notes.txt", source: "ssh", hostId: "ssh-1" })} />);
  await screen.findByRole("textbox", { name: "code editor" });
  fireEvent.change(editor(), { target: { value: "edited" } });
  fireEvent.keyDown(editor(), { key: "s", ctrlKey: true });
  act(() => publishFileDeletion({ path: "/notes.txt", source: "ssh", hostId: "ssh-1", isDirectory: false }));
  await act(async () => pending.resolve(6));
  expect(screen.queryByRole("textbox", { name: "code editor" })).toBeNull();
  expect(screen.queryByRole("button", { name: t("panels.fileViewer.save") })).toBeNull();
});

it("does not queue a close-flush write after the remote file is deleted during an in-flight save", async () => {
  vi.useFakeTimers();
  autoSave(true);
  const pending = deferred<number>();
  mocks.sshWriteFile.mockReturnValueOnce(pending.promise).mockResolvedValue(20);
  const view = render(<FileViewerPanel {...panelProps({ path: "/notes.txt", source: "ssh", hostId: "ssh-1" })} />);
  fireEvent.change(await shownEditor(), { target: { value: "first" } });
  await act(async () => vi.advanceTimersByTimeAsync(1000));
  fireEvent.change(editor(), { target: { value: "last edit" } });
  view.unmount();
  act(() => publishFileDeletion({ source: "ssh", hostId: "ssh-1", path: "/notes.txt", isDirectory: false }));
  await act(async () => pending.resolve(5));
  expect(mocks.sshWriteFile).toHaveBeenCalledTimes(1);
  await vi.waitFor(() => expect(mocks.drafts.has("ssh:ssh-1:/notes.txt")).toBe(false));
});

it("restores Markdown in source mode and keeps that mode when explicitly discarding edits", async () => {
  vi.mocked(readFile).mockResolvedValue({ ...textFile("/notes.md", "# Disk"), kind: "markdown" });
  await keepDraft("local::/notes.md", "# Restored", "# Disk");
  render(<FileViewerPanel {...panelProps({ path: "/notes.md", source: "local" })} />);
  await screen.findByRole("textbox", { name: "code editor" });
  expect(editor().value).toBe("# Restored");
  fireEvent.click(screen.getByRole("button", { name: t("common.preview") }));
  expect(screen.queryByRole("textbox", { name: "code editor" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: t("panels.fileViewer.editSource") }));
  fireEvent.change(editor(), { target: { value: "# Discard this" } });
  fireEvent.click(screen.getByRole("button", { name: t("common.refresh") }));
  await waitFor(() => expect(editor().value).toBe("# Disk"));
  expect(mocks.drafts.has("local::/notes.md")).toBe(false);
});

it("shows the line a link asked for, in the source of a Markdown file", async () => {
  vi.mocked(readFile).mockResolvedValue({ ...textFile("/docs/guide.md", "# Guide"), kind: "markdown" });
  const target = { path: "/docs/guide.md", source: "local" as const };
  requestFileReveal(target, { line: 42 });
  render(<FileViewerPanel {...panelProps(target)} />);
  await screen.findByRole("textbox", { name: "code editor" });
  await waitFor(() => expect(readFileReveal(target)).toBeUndefined());
  expect(mocks.revealedLine).toHaveBeenCalledExactlyOnceWith(42);
});

describe("SVG fences in rendered Markdown", () => {
  const target = { path: "/docs/plan.md", source: "local" } as const;
  const svg = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 240 80">';
  const diagram = `${svg}\n  <title>  A &amp; B  </title>\n  <path d="M0 0L20 20"/>\n</svg>\n`;
  const fence = (body: string, language = "svg") => `~~~${language}\n${body}\n~~~`;
  const panel = () => <FileViewerPanel {...panelProps({ ...target })} />;

  async function open(content: string) {
    vi.mocked(readFile).mockResolvedValue({ ...textFile(target.path, content), kind: "markdown" });
    const view = render(panel());
    await screen.findByRole("button", { name: t("panels.fileViewer.editSource") });
    return view;
  }

  it("shows a titled image at the viewBox width and keeps the XML out of the page", async () => {
    const { container } = await open(fence(diagram));
    const image = screen.getByRole("img", { name: "A & B" });
    expect(image.getAttribute("src")).toBe(`data:image/svg+xml;charset=utf-8,${encodeURIComponent(diagram)}`);
    expect(image.getAttribute("width")).toBe("240");
    expect(container.querySelector(".prose-terminal pre, .prose-terminal svg title")).toBeNull();
  });

  it("names an untitled diagram as an image and respects its intrinsic size", async () => {
    const sized = svg.replace("<svg", '<svg width="60" height="20"');
    await open(fence(`${sized}<g><title>Node</title></g></svg>`));
    expect(screen.getByRole("img", { name: t("agents.chat.image.label") }).hasAttribute("width")).toBe(false);
  });

  it("never shrinks a diagram below half its own width", async () => {
    const sized = svg.replace("<svg", '<svg width="1360" height="120"');
    await open(`${fence(diagram)}\n\n${fence(`${sized}<title>Wide</title></svg>`)}`);
    expect(screen.getByRole("img", { name: "A & B" }).style.minWidth).toBe("120px");
    const wide = screen.getByRole("img", { name: "Wide" });
    Object.defineProperty(wide, "naturalWidth", { value: 1360 });
    fireEvent.load(wide);
    expect(wide.style.minWidth).toBe("680px");
  });

  it.each([
    ["malformed XML", fence(`${svg}<g></svg>`)],
    ["an outside image", fence(`${svg}<image href="side.png"/></svg>`)],
    ["over 512 KiB", fence(`${svg}${"é".repeat(256 * 1024)}</svg>`)],
    ["another language", fence(diagram, "xml")],
    ["no language", fence(diagram, "")],
  ])("keeps %s as code beside a diagram", async (_, example) => {
    const { container } = await open(`${example}\n\n${fence(diagram)}`);
    expect(container.querySelectorAll("pre")).toHaveLength(1);
    expect(container.querySelector("pre code")?.textContent).toBe(example.slice(example.indexOf("\n") + 1, -3));
    expect(screen.getByRole("img", { name: "A & B" })).toBeTruthy();
  });

  it("leaves raw SVG as text beside an image", async () => {
    const { container } = await open(`${svg}</svg>\n\n${fence(diagram)}`);
    expect(container.textContent).toContain(`${svg}</svg>`);
    expect(screen.getAllByRole("img")).toHaveLength(1);
  });

  it("switches just the block and copies its exact source in either view", async () => {
    const { container } = await open(fence(diagram));
    const click = (name: string) => fireEvent.click(screen.getByRole("button", { name }));
    click(t("common.copyCode"));
    expect(mocks.copy).toHaveBeenCalledExactlyOnceWith(diagram);
    click(t("panels.fileViewer.showSource"));
    expect(screen.queryByRole("img")).toBeNull();
    expect(container.querySelector("pre code.language-svg")?.textContent).toBe(`${diagram}\n`);
    click(t("common.copyCode"));
    expect(mocks.copy).toHaveBeenNthCalledWith(2, diagram);
    click(t("common.preview"));
    expect(screen.getByRole("img", { name: "A & B" })).toBeTruthy();
    expect(screen.queryByRole("textbox")).toBeNull();
  });

  it("stays in the editor through partial changes and checks the draft on Preview", async () => {
    const { container } = await open(fence(diagram));
    fireEvent.click(screen.getByRole("button", { name: t("panels.fileViewer.editSource") }));
    const input = await shownEditor();
    for (const body of [svg, diagram, svg]) {
      fireEvent.change(input, { target: { value: fence(body) } });
      expect(screen.queryByRole("img")).toBeNull();
      expect(container.querySelector("pre")).toBeNull();
    }
    fireEvent.click(screen.getByRole("button", { name: t("common.preview") }));
    expect(container.querySelector("pre code")?.textContent).toBe(`${svg}\n`);
    fireEvent.click(screen.getByRole("button", { name: t("panels.fileViewer.editSource") }));
    fireEvent.change(await shownEditor(), { target: { value: fence(diagram) } });
    fireEvent.click(screen.getByRole("button", { name: t("common.preview") }));
    expect(screen.getByRole("img", { name: "A & B" })).toBeTruthy();
  });

  it("keeps loaded images and the chosen block view on a panel re-render", async () => {
    vi.mocked(readFile).mockResolvedValueOnce({
      ...textFile(target.path, `![Map](map.png)\n\n${fence(diagram)}`), kind: "markdown",
    }).mockResolvedValue({ path: "/docs/map.png", name: "map.png", kind: "image", content: "AAAA", size: 3, mime: "image/png", truncated: false });
    const view = render(panel());
    const map = await screen.findByRole("img", { name: "Map" });
    await waitFor(() => expect(map.getAttribute("src")).toBe("data:image/png;base64,AAAA"));
    fireEvent.click(screen.getByRole("button", { name: t("panels.fileViewer.showSource") }));
    view.rerender(panel());
    expect(screen.getByRole("img", { name: "Map" })).toBe(map);
    expect(readFile).toHaveBeenCalledTimes(2);
    expect(view.container.querySelector("pre code")?.textContent).toBe(`${diagram}\n`);
  });
});

it("shows Markdown images that use a path relative to the document", async () => {
  vi.mocked(readFile).mockImplementation(async (path) =>
    path === "/docs/gallery.md"
      ? { ...textFile(path, "# Gallery\n\n![Dark type](mockups/retro/type-dark.png)"), kind: "markdown" }
      : { path, name: "type-dark.png", kind: "image", content: "iVBORw0K", size: 6, mime: "image/png", truncated: false },
  );
  render(<FileViewerPanel {...panelProps({ path: "/docs/gallery.md", source: "local" })} />);
  const image = await screen.findByRole("img", { name: "Dark type" });
  await waitFor(() => expect(image.getAttribute("src")).toBe("data:image/png;base64,iVBORw0K"));
  expect(readFile).toHaveBeenCalledWith("/docs/mockups/retro/type-dark.png");
});

it("marks a Markdown image whose file cannot be read instead of showing a broken image", async () => {
  vi.mocked(readFile).mockImplementation(async (path) => {
    if (path === "/docs/gallery.md") return { ...textFile(path, "![Missing shot](shots/missing.png)"), kind: "markdown" };
    throw new Error(`${path}: No such file or directory (os error 2)`);
  });
  render(<FileViewerPanel {...panelProps({ path: "/docs/gallery.md", source: "local" })} />);
  await waitFor(() => expect(screen.getByRole("img", { name: "Missing shot" }).tagName).toBe("SPAN"));
  expect(screen.getByRole("img", { name: "Missing shot" }).getAttribute("title")).toBe("/docs/shots/missing.png");
});

it("reads relative Markdown images of a remote file over the same SSH host", async () => {
  mocks.sshReadFile.mockImplementation(async ({ path }: { path: string }) =>
    path === "/srv/repo/README.md"
      ? { ...textFile(path, "![Logo](../media/logo.png)"), kind: "markdown" }
      : { path, name: "logo.png", kind: "image", content: "AAAA", size: 3, mime: "image/png", truncated: false },
  );
  render(<FileViewerPanel {...panelProps({ path: "/srv/repo/README.md", source: "ssh", hostId: "ssh-1" })} />);
  const image = await screen.findByRole("img", { name: "Logo" });
  await waitFor(() => expect(image.getAttribute("src")).toBe("data:image/png;base64,AAAA"));
  expect(mocks.sshReadFile).toHaveBeenCalledWith({ id: undefined, connectOpts: { host: "example.com", user: "dev" }, path: "/srv/media/logo.png" });
  expect(readFile).not.toHaveBeenCalled();
});

it("shows a remote Markdown image as a placeholder that opens in the browser, never fetching it", async () => {
  vi.mocked(readFile).mockImplementation(async (path) => ({
    ...textFile(path, "[![Build status](https://ci.example.com/badge.svg)](https://ci.example.com)"),
    kind: "markdown",
  }));
  render(<FileViewerPanel {...panelProps({ path: "/docs/README.md", source: "local" })} />);
  const open = await screen.findByRole("button", { name: t("common.openRemoteImage") });
  expect(screen.getByText("Build status")).toBeTruthy();
  expect(document.querySelector('img[src^="https:"]')).toBeNull();
  const followed = fireEvent.click(open);
  expect(followed).toBe(false);
  expect(openUrl).toHaveBeenCalledExactlyOnceWith("https://ci.example.com/badge.svg");
  expect(readFile).toHaveBeenCalledTimes(1);
});

describe("PDFs", () => {
  const pdf = (overrides: Partial<FileContent> = {}): FileContent => ({
    path: "/work/brief.pdf", name: "brief.pdf", kind: "pdf", mime: "application/pdf",
    content: "JVBERi0=", size: 5, truncated: false, ...overrides,
  });
  const frame = () => screen.queryByTitle("brief.pdf") as HTMLIFrameElement | null;
  const sentence = () => screen.queryByText(t("panels.fileViewer.pdfNotDisplayable"));
  const opener = () => screen.queryByRole("button", { name: t("panels.fileViewer.openInDefaultApp") });
  // jsdom has no object URLs.
  const original = { create: URL.createObjectURL, revoke: URL.revokeObjectURL };
  const createObjectURL = vi.fn((blob: Blob) => `blob:pdf-${blob.size}-${blob.type}`);
  const revokeObjectURL = vi.fn();
  beforeEach(() => {
    URL.createObjectURL = createObjectURL;
    URL.revokeObjectURL = revokeObjectURL;
  });
  afterEach(() => {
    URL.createObjectURL = original.create;
    URL.revokeObjectURL = original.revoke;
    createObjectURL.mockClear();
    revokeObjectURL.mockReset();
  });

  it("shows inline bytes in a frame from a blob URL kept while it is shown, never a data: URI", async () => {
    vi.mocked(readFile).mockResolvedValue(pdf());
    const { unmount } = render(<FileViewerPanel {...panelProps({ path: "/work/brief.pdf", source: "local" })} />);
    await waitFor(() => expect(frame()?.getAttribute("src")).toBe("blob:pdf-5-application/pdf"));
    expect(document.querySelector("object")).toBeNull();
    expect(revokeObjectURL).not.toHaveBeenCalled();
    unmount();
    expect(revokeObjectURL).toHaveBeenCalledExactlyOnceWith("blob:pdf-5-application/pdf");
  });

  it("puts the sentence under the frame once it loads, where a drawn page covers it, and offers the default app", async () => {
    vi.mocked(readFile).mockResolvedValue(pdf());
    render(<FileViewerPanel {...panelProps({ path: "/work/brief.pdf", source: "local" })} />);
    await waitFor(() => expect(frame()).toBeTruthy());
    expect(sentence()).toBeNull();
    expect(screen.getByText(t("common.loading")).closest("[aria-hidden=true]")).toBeTruthy();
    expect(opener()).toBeTruthy();

    fireEvent.load(frame() as HTMLIFrameElement);
    expect(screen.queryByText(t("common.loading"))).toBeNull();
    expect(sentence()?.closest("[aria-hidden=true]")).toBeTruthy();
    expect(frame()?.getAttribute("src")).toBe("blob:pdf-5-application/pdf");
  });

  it("puts the sentence there after a while when the frame fires no load event, as WebKitGTK's PDF frames don't", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      vi.mocked(readFile).mockResolvedValue(pdf());
      render(<FileViewerPanel {...panelProps({ path: "/work/brief.pdf", source: "local" })} />);
      await waitFor(() => expect(frame()).toBeTruthy());
      // The 6 s starts in an effect, which React may run a task after the
      // frame is in the document (#2697). Moving the clock before it runs
      // would start the timer late; let it run first.
      await act(async () => {});
      expect(sentence()).toBeNull();
      act(() => {
        vi.advanceTimersByTime(5_000);
      });
      expect(sentence()).toBeNull();
      act(() => {
        vi.advanceTimersByTime(1_000);
      });
      expect(sentence()?.closest("[aria-hidden=true]")).toBeTruthy();
      expect(screen.queryByText(t("common.loading"))).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it.each([
    ["cut off at the read limit", { truncated: true, size: 30 * 1024 * 1024 }],
    ["empty", { content: "", size: 0 }],
  ])("says a PDF %s cannot be displayed, without a frame", async (_case, overrides) => {
    vi.mocked(readFile).mockResolvedValue(pdf(overrides));
    render(<FileViewerPanel {...panelProps({ path: "/work/brief.pdf", source: "local" })} />);
    await waitFor(() => expect(sentence()).toBeTruthy());
    expect(sentence()?.closest("[aria-hidden]")).toBeNull();
    expect(frame()).toBeNull();
    expect(createObjectURL).not.toHaveBeenCalled();
    expect(opener()).toBeTruthy();
  });

  it("offers no local opener for a PDF read over SSH", async () => {
    mocks.sshReadFile.mockResolvedValue(pdf({ path: "/srv/out/brief.pdf" }));
    render(<FileViewerPanel {...panelProps({ path: "/srv/out/brief.pdf", source: "ssh", hostId: "ssh-1" })} />);
    await waitFor(() => expect(frame()?.getAttribute("src")).toBe("blob:pdf-5-application/pdf"));
    expect(opener()).toBeNull();
  });
});

describe("HTML pages", () => {
  const frame = () => screen.getByTitle("report.html") as HTMLIFrameElement;

  it("opens a local page rendered with scripts blocked and toggles to its editable source", async () => {
    const page = '<!doctype html><html><body><h1>Results</h1><img src="charts/a.png" alt="Chart"><script>run()</script></body></html>';
    vi.mocked(readFile).mockImplementation(async (path) =>
      path === "/work/report.html"
        ? textFile(path, page)
        : { path, name: "a.png", kind: "image", content: "iVBORw0K", size: 6, mime: "image/png", truncated: false },
    );
    render(<FileViewerPanel {...panelProps({ path: "/work/report.html", source: "local" })} />);
    await waitFor(() => expect(frame().getAttribute("srcdoc")).toContain("<h1>Results</h1>"));
    expect(frame().getAttribute("sandbox")).toBe("allow-same-origin");
    expect(frame().getAttribute("srcdoc")).toContain('src="data:image/png;base64,iVBORw0K"');
    expect(readFile).toHaveBeenCalledWith("/work/charts/a.png");
    expect(screen.queryByRole("textbox", { name: "code editor" })).toBeNull();
    expect(screen.getByText(t("panels.fileViewer.htmlScriptsBlocked"))).toBeTruthy();
    expect(screen.getByRole("button", { name: t("panels.fileViewer.openInDefaultApp") })).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: t("panels.fileViewer.editSource") }));
    expect(editor().value).toBe(page);
    fireEvent.change(editor(), { target: { value: "<h1>Edited</h1>" } });
    fireEvent.click(screen.getByRole("button", { name: t("common.preview") }));
    await waitFor(() => expect(frame().getAttribute("srcdoc")).toContain("<h1>Edited</h1>"));
    expect(screen.queryByText(t("panels.fileViewer.htmlScriptsBlocked"))).toBeNull();
  });

  it("restores unsaved HTML edits in source mode", async () => {
    vi.mocked(readFile).mockResolvedValue(textFile("/work/report.html", "<p>Disk</p>"));
    await keepDraft("local::/work/report.html", "<p>Restored</p>", "<p>Disk</p>");
    render(<FileViewerPanel {...panelProps({ path: "/work/report.html", source: "local" })} />);
    await screen.findByRole("textbox", { name: "code editor" });
    expect(editor().value).toBe("<p>Restored</p>");
  });

  it("reads a remote page's images over the same SSH host and offers no local opener", async () => {
    mocks.sshReadFile.mockImplementation(async ({ path }: { path: string }) =>
      path === "/srv/out/report.html"
        ? textFile(path, '<img src="../media/logo.png"><button onclick="go()">Go</button>')
        : { path, name: "logo.png", kind: "image", content: "AAAA", size: 3, mime: "image/png", truncated: false },
    );
    render(<FileViewerPanel {...panelProps({ path: "/srv/out/report.html", source: "ssh", hostId: "ssh-1" })} />);
    await waitFor(() => expect(frame().getAttribute("srcdoc")).toContain('src="data:image/png;base64,AAAA"'));
    expect(mocks.sshReadFile).toHaveBeenCalledWith({ id: undefined, connectOpts: { host: "example.com", user: "dev" }, path: "/srv/media/logo.png" });
    expect(screen.getByText(t("panels.fileViewer.htmlScriptsBlocked"))).toBeTruthy();
    expect(screen.queryByRole("button", { name: t("panels.fileViewer.openInDefaultApp") })).toBeNull();
    expect(readFile).not.toHaveBeenCalled();
  });
});

describe("a file shown only", () => {
  it("shows text in a read-only editor that never saves", async () => {
    vi.mocked(readFile).mockResolvedValue(textFile("/tmp/dure-received-x/notes.txt", "from the agent"));
    autoSave(true, 50);
    render(<FileViewerPanel {...panelProps({ path: "/tmp/dure-received-x/notes.txt", source: "local" })} readOnly />);
    await screen.findByRole("textbox", { name: "code editor" });
    expect(editor().value).toBe("from the agent");
    expect(editor().readOnly).toBe(true);
    fireEvent.change(editor(), { target: { value: "changed" } });
    fireEvent.keyDown(editor(), { key: "s", metaKey: true });
    // A save writes a task later, and autosave after its delay.
    await act(() => new Promise((resolve) => setTimeout(resolve, 1000)));
    expect(editor().value).toBe("from the agent");
    expect(screen.queryByRole("button", { name: t("common.save") })).toBeNull();
    expect(writeFile).not.toHaveBeenCalled();
  });

  it("renders Markdown and HTML with no source toggle, ignoring an unsaved draft", async () => {
    vi.mocked(readFile).mockImplementation(async (path) =>
      path.endsWith(".md") ? { ...textFile(path, "# Plan"), kind: "markdown" } : textFile(path, "<h1>Results</h1>"),
    );
    await keepDraft("local::/tmp/dure-received-x/report.html", "<p>Draft</p>", "<h1>Results</h1>");
    const { unmount } = render(
      <FileViewerPanel {...panelProps({ path: "/tmp/dure-received-x/plan.md", source: "local" })} readOnly />,
    );
    expect(await screen.findByRole("heading", { name: "Plan" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: t("panels.fileViewer.editSource") })).toBeNull();
    unmount();

    render(<FileViewerPanel {...panelProps({ path: "/tmp/dure-received-x/report.html", source: "local" })} readOnly />);
    const page = await screen.findByTitle("report.html");
    await waitFor(() => expect(page.getAttribute("srcdoc")).toContain("<h1>Results</h1>"));
    expect(page.getAttribute("srcdoc")).not.toContain("Draft");
    expect(screen.queryByRole("textbox", { name: "code editor" })).toBeNull();
    expect(screen.queryByRole("button", { name: t("panels.fileViewer.editSource") })).toBeNull();
    expect(screen.queryByRole("button", { name: t("panels.fileViewer.revert") })).toBeNull();
    expect(writeFile).not.toHaveBeenCalled();
  });
});

describe("streamed presented media", () => {
  const streamed = (path: string, kind: "video" | "pdf", mime: string): FileContent => ({
    path, name: path.split("/").pop() ?? path, kind, mime, content: "", size: 3 * 1024 * 1024 * 1024,
    truncated: false, stream: `token-${kind}`,
  });

  it("loads a streamed video and PDF from the presented-media route instead of inline bytes", async () => {
    const read = vi.fn(async ({ path }: { path: string }) =>
      path.endsWith(".pdf") ? streamed(path, "pdf", "application/pdf") : streamed(path, "video", "video/mp4"));
    const io = { ...fileDocumentIO, read };
    const { rerender } = render(
      <FileDocumentIOContext.Provider value={io}>
        <FileViewerPanel {...panelProps({ path: "/work/long recording.mp4", source: "local" })} />
      </FileDocumentIOContext.Provider>,
    );
    await waitFor(() => expect(document.querySelector("video")?.getAttribute("src")).toBe("dure-media://localhost/token-video"));
    expect(document.querySelector("video")?.hasAttribute("controls")).toBe(true);
    expect(screen.queryByText(t("panels.fileViewer.mediaPreviewCap"))).toBeNull();
    expect(screen.getByText(/3072\.0 MB/)).toBeTruthy();
    rerender(
      <FileDocumentIOContext.Provider value={io}>
        <FileViewerPanel {...panelProps({ path: "/work/report.pdf", source: "local" })} />
      </FileDocumentIOContext.Provider>,
    );
    await waitFor(() => expect(screen.getByTitle("report.pdf").getAttribute("src")).toBe("dure-media://localhost/token-pdf"));
    expect(read).toHaveBeenCalledWith(expect.objectContaining({ path: "/work/report.pdf", source: "local" }));
    expect(readFile).not.toHaveBeenCalled();
  });
});

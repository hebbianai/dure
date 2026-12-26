import { afterEach, describe, expect, it, vi } from "vitest";
import type { FileDraft } from "@/lib/ipc/fileDrafts";
import type { FileContent } from "@/lib/ipc/files";
import { checkpointWindowWork } from "@/lib/persistence/windowWorkCheckpoint";
import { sha256Hex } from "@/lib/platform/sha256";
import { createFileDocument, fileDraftsSettled, type FileDocumentIO } from "./fileDocument";

const target = { path: "/repo/file.txt", source: "local" as const };
const file: FileContent = { ...target, name: "file.txt", kind: "text", content: "disk", size: 4, truncated: false };
const KEY = "local::/repo/file.txt";
const kept = async (content: string, startedFrom: string): Promise<FileDraft> =>
  ({ content, base: await sha256Hex(new TextEncoder().encode(startedFrom)), token: "earlier" });
/** `drafts` is the disk: a second setup with it is the app after a restart. */
function setup(drafts = new Map<string, FileDraft>(), disk = { content: file.content }) {
  const io: FileDocumentIO = {
    read: vi.fn(async () => ({ ...file, content: disk.content })), findCandidates: vi.fn(async () => []),
    write: vi.fn(async (_target, content) => { disk.content = content; return 4; }),
    readDraft: vi.fn(async (key) => drafts.get(key) ?? null),
    writeDraft: vi.fn(async (key, draft) => { drafts.set(key, draft); }),
    removeDraft: vi.fn(async (key, token) => { if (drafts.get(key)?.token === token) drafts.delete(key); }),
    notify: vi.fn(),
  };
  return { io, drafts, disk, document: createFileDocument(target, io) };
}
afterEach(() => vi.useRealTimers());

it("resolves a unique candidate once and preserves the selected path for reads and writes", async () => {
  const { io, document } = setup();
  vi.mocked(io.read).mockRejectedValueOnce(new Error("missing"));
  vi.mocked(io.findCandidates).mockResolvedValueOnce(["/repo/nested/file.txt"]);
  await document.load();
  document.change("new");
  await document.save();
  expect(io.read).toHaveBeenLastCalledWith({ ...target, path: "/repo/nested/file.txt" });
  expect(io.write).toHaveBeenCalledWith({ ...target, path: "/repo/nested/file.txt" }, "new");
  expect(io.findCandidates).toHaveBeenCalledTimes(1);
});

it("shows multiple candidates and keeps a failed candidate lookup from hiding the read error", async () => {
  const { io, document } = setup();
  vi.mocked(io.read).mockRejectedValue(new Error("denied"));
  vi.mocked(io.findCandidates).mockResolvedValueOnce(["/one", "/two"]).mockRejectedValue(new Error("lookup denied"));
  await document.load();
  expect(document.getSnapshot()).toMatchObject({ candidates: ["/one", "/two"], loading: false, error: null });
  await document.load("/two");
  expect(document.getSnapshot()).toMatchObject({ path: "/two", loading: false, error: "Error: denied" });
});

it("refresh waits for the submitted write before reading and discarding the draft", async () => {
  const { io, document, drafts } = setup();
  let finish!: (bytes: number) => void;
  vi.mocked(io.write).mockReturnValue(new Promise((resolve) => { finish = resolve; }));
  await document.load();
  document.change("saved");
  const save = document.save();
  document.change("discard me");
  await vi.waitFor(() => expect(io.write).toHaveBeenCalled());
  const reload = document.load(target.path, true);
  // The first load and the look before the write.
  expect(io.read).toHaveBeenCalledTimes(2);
  vi.mocked(io.read).mockResolvedValue({ ...file, content: "saved" });
  finish(5);
  await Promise.all([save, reload]);
  expect(document.getSnapshot()).toMatchObject({ draft: null, file: { content: "saved" }, saving: false });
  await vi.waitFor(() => expect(drafts.size).toBe(0));
});

it("debounces edits, changes delay without flushing, and suppresses unchanged failed autosaves", async () => {
  vi.useFakeTimers();
  const { io, document } = setup();
  await document.load();
  document.configureAutoSave(true, 500);
  document.change("first");
  await vi.advanceTimersByTimeAsync(400);
  document.change("second");
  document.configureAutoSave(true, 200);
  await vi.advanceTimersByTimeAsync(199);
  expect(io.write).not.toHaveBeenCalled();
  vi.mocked(io.write).mockRejectedValueOnce(new Error("read only"));
  await vi.advanceTimersByTimeAsync(1);
  await vi.advanceTimersByTimeAsync(1000);
  expect(io.write).toHaveBeenCalledTimes(1);
  expect(document.getSnapshot().draft).toBe("second");
  await document.save();
  expect(io.write).toHaveBeenCalledTimes(2);
  expect(document.getSnapshot().draft).toBeNull();
  document.detach();
});

it("retains a closed draft across an abandoned read and never autosaves truncated content", async () => {
  const { io, document, drafts } = setup();
  drafts.set(KEY, await kept("retained", "disk"));
  let finish!: (file: FileContent) => void;
  vi.mocked(io.read).mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
  const read = document.load();
  await vi.waitFor(() => expect(io.read).toHaveBeenCalled());
  document.detach();
  finish(file);
  await read;
  expect(drafts.get(KEY)?.content).toBe("retained");
  vi.mocked(io.read).mockResolvedValue({ ...file, truncated: true });
  await document.load();
  document.change("partial");
  await document.save();
  expect(io.write).not.toHaveBeenCalled();
  await document.detach();
  expect(drafts.get(KEY)?.content).toBe("retained");
});

it("can retry a synchronous adapter failure without retaining a completed write as in-flight", async () => {
  const { io, document } = setup();
  await document.load();
  document.change("new");
  vi.mocked(io.write).mockImplementationOnce(() => { throw new Error("adapter failed before submission"); });
  await document.save();
  await document.save();
  expect(io.write).toHaveBeenCalledTimes(2);
  expect(document.getSnapshot()).toMatchObject({ draft: null, saving: false });
});

it("does not retry unchanged failed autosave content just because the pane closes", async () => {
  vi.useFakeTimers();
  const { io, document, drafts } = setup();
  await document.load();
  document.configureAutoSave(true, 200);
  vi.mocked(io.write).mockRejectedValue(new Error("read only"));
  document.change("retain after failure");
  await vi.advanceTimersByTimeAsync(200);
  await document.detach();
  expect(io.write).toHaveBeenCalledTimes(1);
  expect(drafts.get(KEY)?.content).toBe("retain after failure");
});

it("reloads a clean document when its file is opened again and keeps unsaved edits", async () => {
  const { io, document } = setup();
  await document.load();
  vi.mocked(io.read).mockResolvedValueOnce({ ...file, content: "rewritten", size: 9 });
  document.reopened();
  await vi.waitFor(() => expect(document.getSnapshot().file?.content).toBe("rewritten"));
  expect(io.read).toHaveBeenCalledTimes(2);
  document.change("my edit");
  document.reopened();
  await Promise.resolve();
  expect(io.read).toHaveBeenCalledTimes(2);
  expect(document.getSnapshot()).toMatchObject({ draft: "my edit", file: { content: "rewritten" } });
});

it("shows an unsaved edit again after the app ended without a word, and leaves the file alone (#4123)", async () => {
  vi.useFakeTimers();
  const before = setup();
  await before.document.load();
  before.document.change("half");
  await vi.advanceTimersByTimeAsync(300);
  // Typing on doesn't put the copy off.
  before.document.change("half a thought");
  await vi.advanceTimersByTimeAsync(200);
  await vi.waitFor(() => expect(before.drafts.get(KEY)?.content).toBe("half a thought"));

  const after = setup(before.drafts);
  await after.document.load();
  expect(after.document.getSnapshot()).toMatchObject({ draft: "half a thought", restoredDraft: true, diskChanged: false, file: { content: "disk" } });
  expect(after.io.notify).toHaveBeenCalledWith("restored");
  expect(before.io.write).not.toHaveBeenCalled();
  expect(after.io.write).not.toHaveBeenCalled();
});

it.each([
  ["saved", (document: ReturnType<typeof createFileDocument>) => document.save()],
  ["discarded", async (document: ReturnType<typeof createFileDocument>) => document.revert()],
])("lets go of the copy when the restored edit is %s", async (_how, finish) => {
  const { document, drafts } = setup(new Map([[KEY, await kept("my edit", "disk")]]));
  await document.load();
  await finish(document);
  await vi.waitFor(() => expect(drafts.size).toBe(0));
});

it("lets go of a copy that the file already says, such as after a crash during a save", async () => {
  const { document, drafts, io } = setup(new Map([[KEY, await kept("disk", "older")]]));
  await document.load();
  expect(document.getSnapshot()).toMatchObject({ draft: null, diskChanged: false });
  await vi.waitFor(() => expect(drafts.size).toBe(0));
  expect(io.notify).not.toHaveBeenCalled();
});

describe("when the file changed on disk meanwhile (#4123)", () => {
  async function changed() {
    const opened = setup(new Map([[KEY, await kept("my edit", "older")]]));
    opened.document.configureAutoSave(true, 200);
    await opened.document.load();
    return opened;
  }

  it("shows both and saves nothing until the person chooses, auto-save included", async () => {
    vi.useFakeTimers();
    const { document, drafts, io } = await changed();
    expect(document.getSnapshot()).toMatchObject({ draft: "my edit", diskChanged: true, file: { content: "disk" } });
    await document.save();
    await vi.advanceTimersByTimeAsync(5_000);
    await document.detach();
    expect(io.write).not.toHaveBeenCalled();
    const { base } = await kept("my edit", "older");
    expect(drafts.get(KEY)).toMatchObject({ content: "my edit", base });
  });

  it("goes on with the edit on top of the file as it is now", async () => {
    const { document, drafts, io } = await changed();
    document.configureAutoSave(false, 200);
    document.keepEdit();
    expect(document.getSnapshot()).toMatchObject({ draft: "my edit", diskChanged: false });
    expect(io.write).not.toHaveBeenCalled();
    const { base } = await kept("my edit", "disk");
    await vi.waitFor(() => expect(drafts.get(KEY)?.base).toBe(base));
    await document.save();
    expect(io.write).toHaveBeenCalledWith(target, "my edit");
  });

  it("goes back to the file and drops the edit", async () => {
    const { document, drafts, io } = await changed();
    document.revert();
    expect(document.getSnapshot()).toMatchObject({ draft: null, diskChanged: false });
    await vi.waitFor(() => expect(drafts.size).toBe(0));
    expect(io.write).not.toHaveBeenCalled();
  });
});

it("says once that an edit can't be kept, and again only after one was", async () => {
  vi.useFakeTimers();
  const { document, io } = setup();
  await document.load();
  const type = async (text: string) => {
    document.change(text);
    await vi.advanceTimersByTimeAsync(500);
    await vi.waitFor(() => expect(io.writeDraft).toHaveBeenLastCalledWith(KEY, expect.objectContaining({ content: text })));
    await vi.advanceTimersByTimeAsync(0);
  };
  const tooLarge = new Error("file_draft_too_large");
  vi.mocked(io.writeDraft).mockRejectedValueOnce(tooLarge).mockRejectedValueOnce(tooLarge);
  await type("large");
  await type("larger");
  expect(vi.mocked(io.notify).mock.calls).toEqual([["notKept", tooLarge]]);
  await type("small");
  vi.mocked(io.writeDraft).mockRejectedValueOnce(tooLarge);
  await type("large again");
  expect(io.notify).toHaveBeenCalledTimes(2);
  expect(document.getSnapshot().draft).toBe("large again");
});

it("opens a file again at once with the edit its closing pane is still writing", async () => {
  const { document, drafts, io } = setup();
  await document.load();
  document.change("typed just before closing");
  void document.detach();
  const reopened = createFileDocument(target, io);
  await reopened.load();
  expect(reopened.getSnapshot().draft).toBe("typed just before closing");
  expect(drafts.size).toBe(1);
});

describe("when a file is closed with an unsaved edit and opened again at once (#4255)", () => {
  function deferred<T>() {
    let resolve!: (value: T) => void;
    const promise = new Promise<T>((done) => { resolve = done; });
    return { promise, resolve };
  }

  it("shows the edit once, after its held write, and keeps what is typed next", async () => {
    const { document, drafts, io } = setup();
    await document.load();
    document.change("typed just before closing");
    const held = deferred<void>();
    vi.mocked(io.writeDraft).mockImplementationOnce(async (key, draft) => { await held.promise; drafts.set(key, draft); });
    const closing = document.detach();
    const reopened = createFileDocument(target, io);
    const opening = reopened.load();
    await vi.waitFor(() => expect(io.writeDraft).toHaveBeenCalledTimes(1));
    // Nothing can be typed that the held write would land over.
    reopened.change("too early");
    expect(reopened.getSnapshot()).toMatchObject({ loading: true, draft: null });
    expect(io.readDraft).toHaveBeenCalledTimes(1);
    held.resolve();
    await Promise.all([closing, opening]);
    expect(reopened.getSnapshot()).toMatchObject({ draft: "typed just before closing", diskChanged: false, file: { content: "disk" } });
    reopened.change("newer");
    await reopened.detach();
    expect(drafts.get(KEY)?.content).toBe("newer");
  });

  /** Closed while "first" is still being saved and "last" is typed after it;
   * `reopened` shows "last" before that save ends. */
  async function closedDuringSave() {
    const closed = setup();
    await closed.document.load();
    const held = deferred<number>();
    vi.mocked(closed.io.write).mockImplementationOnce(async (_target, content) => {
      const size = await held.promise;
      closed.disk.content = content;
      return size;
    });
    closed.document.change("first");
    const saving = closed.document.save();
    closed.document.change("last");
    await closed.document.detach();
    const reopened = setup(closed.drafts, closed.disk);
    await reopened.document.load();
    expect(reopened.document.getSnapshot()).toMatchObject({ draft: "last", diskChanged: false });
    const finishSave = async () => {
      held.resolve(5);
      await saving;
      await fileDraftsSettled();
      expect(closed.disk.content).toBe("first");
    };
    return { drafts: closed.drafts, disk: closed.disk, reopened, finishSave };
  }

  it("does not put the closed edit over a newer one when its save ends late", async () => {
    const { drafts, reopened, finishSave } = await closedDuringSave();
    reopened.document.change("newer");
    await reopened.document.detach();
    await finishSave();
    expect(drafts.get(KEY)?.content).toBe("newer");
  });

  it("does not bring back an edit discarded before the closed one's save ends", async () => {
    const { drafts, reopened, finishSave } = await closedDuringSave();
    reopened.document.revert();
    await vi.waitFor(() => expect(drafts.size).toBe(0));
    await finishSave();
    expect(drafts.size).toBe(0);
  });

  it("lets go of an edit discarded after the closed one's save ended", async () => {
    const { drafts, reopened, finishSave } = await closedDuringSave();
    await finishSave();
    reopened.document.revert();
    await fileDraftsSettled();
    expect(drafts.size).toBe(0);
  });

  it("keeps the edit on top of the file its own save wrote", async () => {
    const { drafts, disk, finishSave } = await closedDuringSave();
    await finishSave();
    const next = setup(drafts, disk);
    await next.document.load();
    expect(next.document.getSnapshot()).toMatchObject({ draft: "last", diskChanged: false, file: { content: "first" } });
  });
});

describe("when one file is saved again before its last save ended (#4255)", () => {
  /** Holds the next write of `opened` until the test ends it. */
  function holdWrite({ io, disk }: ReturnType<typeof setup>) {
    let land!: () => void;
    let fail!: (error: Error) => void;
    vi.mocked(io.write).mockImplementationOnce((_target, content) => new Promise((resolve, reject) => {
      land = () => { disk.content = content; resolve(content.length); };
      fail = reject;
    }));
    return { land: () => land(), fail: () => fail(new Error("connection lost")) };
  }
  /** Long enough for a save that waits for nothing to be over. */
  async function settle() {
    for (let i = 0; i < 5; i++) await new Promise((resolve) => setTimeout(resolve));
    await fileDraftsSettled();
  }
  /** Closed while "first" is being saved, with "last" typed after it, and
   * opened again. */
  async function reopenedDuringSave(autoSave = false) {
    const closed = setup();
    await closed.document.load();
    if (autoSave) closed.document.configureAutoSave(true, 60_000);
    const first = holdWrite(closed);
    closed.document.change("first");
    void closed.document.save();
    await vi.waitFor(() => expect(closed.io.write).toHaveBeenCalled());
    closed.document.change("last");
    const closing = closed.document.detach();
    await fileDraftsSettled();
    const reopened = setup(closed.drafts, closed.disk);
    await reopened.document.load();
    expect(reopened.document.getSnapshot()).toMatchObject({ draft: "last", diskChanged: false });
    return { closed, closing, reopened, first, drafts: closed.drafts, disk: closed.disk };
  }

  it.each(["land", "fail"] as const)("ends with the newer text when the older save's write is held and then %ss", async (end) => {
    const { reopened, first, drafts, disk } = await reopenedDuringSave();
    const saving = reopened.document.save();
    await settle();
    expect(reopened.io.write).not.toHaveBeenCalled();
    expect(reopened.document.getSnapshot()).toMatchObject({ draft: "last", saving: true });
    first[end]();
    await saving;
    await settle();
    expect(disk.content).toBe("last");
    expect(drafts.size).toBe(0);
    expect(reopened.document.getSnapshot()).toMatchObject({ draft: null, diskChanged: false, saving: false, file: { content: "last" } });
  });

  it("does not take the older save for a change from outside when more was typed since", async () => {
    const { reopened, first, drafts, disk } = await reopenedDuringSave();
    reopened.document.change("last and more");
    const saving = reopened.document.save();
    await settle();
    first.land();
    await saving;
    await settle();
    expect(disk.content).toBe("last and more");
    expect(drafts.size).toBe(0);
    expect(reopened.document.getSnapshot()).toMatchObject({ draft: null, diskChanged: false });
  });

  it("looks at the disk when its turn comes and shows a change from outside", async () => {
    const { reopened, first, disk } = await reopenedDuringSave();
    const saving = reopened.document.save();
    await settle();
    disk.content = "outside";
    first.fail();
    await saving;
    expect(disk.content).toBe("outside");
    expect(reopened.document.getSnapshot()).toMatchObject({ draft: "last", diskChanged: true, file: { content: "outside" } });
  });

  it("shows both when the save before it wrote a newer text than this pane ever had", async () => {
    const first = setup(new Map([[KEY, await kept("v1", "disk")]]));
    const second = setup(first.drafts, first.disk);
    await first.document.load();
    await second.document.load();
    first.document.change("v2");
    const write = holdWrite(first);
    void first.document.save();
    const saving = second.document.save();
    await settle();
    write.land();
    await saving;
    expect(first.disk.content).toBe("v2");
    expect(second.document.getSnapshot()).toMatchObject({ draft: "v1", diskChanged: true, file: { content: "v2" } });
  });

  it("with auto-save on, does not save the closed edit over the newer one", async () => {
    const { closed, closing, reopened, first, drafts, disk } = await reopenedDuringSave(true);
    reopened.document.change("newer");
    const saving = reopened.document.save();
    await settle();
    first.land();
    await Promise.all([closing, saving]);
    await settle();
    expect(disk.content).toBe("newer");
    expect(closed.io.write).toHaveBeenCalledTimes(1);
    expect(drafts.size).toBe(0);
    expect(reopened.document.getSnapshot()).toMatchObject({ draft: null, diskChanged: false });
  });

  it("with auto-save on, does not save the closed edit over an earlier text saved again", async () => {
    const { closing, reopened, first, drafts, disk } = await reopenedDuringSave(true);
    reopened.document.change("first");
    const saving = reopened.document.save();
    await settle();
    first.land();
    await Promise.all([closing, saving]);
    await settle();
    expect(disk.content).toBe("first");
    expect(drafts.size).toBe(0);
    expect(reopened.document.getSnapshot()).toMatchObject({ draft: null, diskChanged: false });
  });

  it("with auto-save on, does not save the closed edit after it was discarded", async () => {
    const { closing, reopened, first, drafts, disk } = await reopenedDuringSave(true);
    reopened.document.revert();
    await settle();
    first.land();
    await closing;
    await settle();
    expect(disk.content).toBe("first");
    expect(drafts.size).toBe(0);
  });

  it("with auto-save on, still saves the closed edit when nobody changed it since", async () => {
    const { closing, first, drafts, disk } = await reopenedDuringSave(true);
    first.land();
    await closing;
    await settle();
    expect(disk.content).toBe("last");
    expect(drafts.size).toBe(0);
  });

  it("shows the older save's text when the edit it belongs to was discarded", async () => {
    const { reopened, first, disk } = await reopenedDuringSave();
    reopened.document.revert();
    reopened.document.change("disk and more");
    const saving = reopened.document.save();
    await settle();
    first.land();
    await saving;
    expect(disk.content).toBe("first");
    expect(reopened.document.getSnapshot()).toMatchObject({ draft: "disk and more", diskChanged: true, file: { content: "first" } });
  });

  it("does not take the older save for a change from outside when it ended before the next began", async () => {
    const { reopened, first, disk } = await reopenedDuringSave();
    first.land();
    await settle();
    reopened.document.change("last and more");
    await reopened.document.save();
    expect(disk.content).toBe("last and more");
    expect(reopened.document.getSnapshot()).toMatchObject({ draft: null, diskChanged: false });
  });

  it("holds up the saves of that file only", async () => {
    const { reopened, first } = await reopenedDuringSave();
    const saving = reopened.document.save();
    const other = createFileDocument({ ...target, path: "/repo/other.txt" }, setup().io);
    await other.load();
    other.change("other");
    await other.save();
    expect(other.getSnapshot()).toMatchObject({ draft: null, saving: false, file: { content: "other" } });
    expect(reopened.document.getSnapshot().saving).toBe(true);
    expect(reopened.io.write).not.toHaveBeenCalled();
    first.land();
    await saving;
  });

  it("goes ahead after a while when the save before it never ends", async () => {
    const closed = setup();
    await closed.document.load();
    vi.useFakeTimers();
    holdWrite(closed);
    closed.document.change("first");
    void closed.document.save();
    await vi.advanceTimersByTimeAsync(0);
    closed.document.change("last");
    await closed.document.detach();
    const reopened = setup(closed.drafts, closed.disk);
    await reopened.document.load();
    const saving = reopened.document.save();
    // A save on a slow server may take more than a minute.
    await vi.advanceTimersByTimeAsync(120_000);
    expect(reopened.io.write).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(120_000);
    await saving;
    expect(closed.disk.content).toBe("last");
    expect(reopened.document.getSnapshot()).toMatchObject({ draft: null, saving: false });
  });

  it("does not let a restart checkpoint of the closed one replace a newer edit", async () => {
    const closed = setup();
    closed.document.attach();
    await vi.waitFor(() => expect(closed.document.getSnapshot().loading).toBe(false));
    const first = holdWrite(closed);
    closed.document.change("first");
    void closed.document.save();
    await vi.waitFor(() => expect(closed.io.write).toHaveBeenCalled());
    closed.document.change("last");
    const checkpoint = checkpointWindowWork().then((resume) => resume(), (error: unknown) => error);
    await settle();
    await closed.document.detach();
    const reopened = setup(closed.drafts, closed.disk);
    await reopened.document.load();
    reopened.document.change("newer");
    await reopened.document.detach();
    first.land();
    // As before: a file closed meanwhile stops the restart.
    expect(await checkpoint).toEqual(new Error("app_restart_documents_changed"));
    await settle();
    expect(closed.drafts.get(KEY)?.content).toBe("newer");
  });
});

it("does not remove the words another window kept for the same file", async () => {
  const { document, drafts } = setup(new Map([[KEY, await kept("mine", "disk")]]));
  await document.load();
  drafts.set(KEY, { ...(await kept("theirs", "disk")), token: "other window" });
  document.revert();
  await document.detach();
  expect(drafts.get(KEY)?.content).toBe("theirs");
});

it("still opens the file when its copy can't be read, and says so", async () => {
  const { document, io } = setup();
  const failure = new Error("denied");
  vi.mocked(io.readDraft).mockRejectedValueOnce(failure);
  await document.load();
  expect(document.getSnapshot()).toMatchObject({ file: { content: "disk" }, error: null, loading: false });
  expect(io.notify).toHaveBeenCalledWith("notRestored", failure);
});

describe("when the same file is open twice (#4123)", () => {
  /** The second one opened while the first was being typed in. */
  async function both() {
    const first = setup();
    await first.document.load();
    first.document.change("v1");
    await vi.waitFor(() => expect(first.drafts.size).toBe(1));
    const second = setup(first.drafts, first.disk);
    await second.document.load();
    expect(second.document.getSnapshot().draft).toBe("v1");
    return { first, second };
  }

  it("does not save an older edit over what the other one saved", async () => {
    const { first, second } = await both();
    first.document.change("v2");
    await first.document.save();
    await second.document.save();
    expect(first.disk.content).toBe("v2");
    expect(second.io.write).not.toHaveBeenCalled();
    expect(second.document.getSnapshot()).toMatchObject({ draft: "v1", diskChanged: true, file: { content: "v2" } });
    // A restart before the choice still shows both.
    await second.document.detach();
    const { base } = await kept("v1", "disk");
    expect(first.drafts.get(KEY)).toMatchObject({ content: "v1", base });
  });

  it("keeps the edit one still shows after the other discarded it", async () => {
    const { first, second } = await both();
    second.document.revert();
    await vi.waitFor(() => expect(first.drafts.size).toBe(0));
    await first.document.detach();
    expect(first.drafts.get(KEY)?.content).toBe("v1");
  });
});

it("does not put an older edit over the newer one another pane kept", async () => {
  const first = setup();
  await first.document.load();
  first.document.change("v1");
  await vi.waitFor(() => expect(first.drafts.size).toBe(1));
  const second = setup(first.drafts, first.disk);
  await second.document.load();
  first.document.change("v2");
  await first.document.detach();
  await second.document.detach();
  expect(first.drafts.get(KEY)?.content).toBe("v2");
});

it("removes the copy of a discarded edit at the next chance when that failed", async () => {
  const warned = vi.spyOn(console, "warn").mockImplementation(() => {});
  const { document, drafts, io } = setup(new Map([[KEY, await kept("my edit", "disk")]]));
  await document.load();
  vi.mocked(io.removeDraft).mockRejectedValueOnce(new Error("locked"));
  document.revert();
  await vi.waitFor(() => expect(warned).toHaveBeenCalled());
  expect(io.notify).not.toHaveBeenCalledWith("notKept", expect.anything());
  await document.detach();
  expect(drafts.size).toBe(0);
  warned.mockRestore();
});

it("says again at closing that the edit can't be kept, because closing loses it", async () => {
  vi.useFakeTimers();
  const { document, io } = setup();
  await document.load();
  vi.mocked(io.writeDraft).mockRejectedValue(new Error("No space left on device"));
  document.change("lost at closing");
  await vi.advanceTimersByTimeAsync(500);
  await vi.waitFor(() => expect(io.notify).toHaveBeenCalledTimes(1));
  await document.detach();
  expect(io.notify).toHaveBeenCalledTimes(2);
});

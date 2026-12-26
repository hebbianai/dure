import { afterEach, describe, expect, it, vi } from "vitest";
import type { FileDraft } from "@/lib/ipc/fileDrafts";
import type { FileContent } from "@/lib/ipc/files";
import { sha256Hex } from "@/lib/platform/sha256";
import { createFileDocument, type FileDocumentIO } from "./fileDocument";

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

import { afterEach, expect, it, vi } from "vitest";
vi.mock("@/lib/ipc", () => ({ readFile: vi.fn(), readPresentedFile: vi.fn(), sshReadFile: vi.fn(), writeFile: vi.fn(), sshWriteFile: vi.fn(), findFileCandidates: vi.fn(), sshFindFileCandidates: vi.fn(), hostToOpts: vi.fn((host) => ({ host: host.host })) }));
vi.mock("@/lib/toast", () => ({ showToast: vi.fn(), showErrorToast: vi.fn() }));
vi.mock("@/lib/ipc/fileDrafts", () => ({ readFileDraft: vi.fn(), writeFileDraft: vi.fn(), removeFileDraft: vi.fn() }));
import { t } from "@/lib/i18n";
import { readFileDraft, removeFileDraft, writeFileDraft } from "@/lib/ipc/fileDrafts";
import { showErrorToast } from "@/lib/toast";
import { readFile, readPresentedFile, writeFile, findFileCandidates, sshReadFile, sshWriteFile, sshFindFileCandidates } from "@/lib/ipc";
import { useStore } from "@/store";
import { fileDocumentIO, presentedFileDocumentIO } from "./fileDocumentIO";
import { fileDraftKey } from "./fileTarget";

afterEach(() => vi.clearAllMocks());
it("routes local reads, candidate search and writes without altering path or content", async () => {
  const target = { source: "local" as const, path: "/a path/name:with colon" };
  await fileDocumentIO.read(target);
  await fileDocumentIO.findCandidates(target);
  await fileDocumentIO.write(target, "unchanged\nbytes");
  expect(readFile).toHaveBeenCalledWith(target.path);
  expect(findFileCandidates).toHaveBeenCalledWith(target.path);
  expect(writeFile).toHaveBeenCalledWith(target.path, "unchanged\nbytes");
  expect(sshReadFile).not.toHaveBeenCalled();
});

it("retains session-only SSH routing and resolves edited hosts at each submission", async () => {
  useStore.setState({ sshHosts: [] });
  const target = { source: "ssh" as const, path: "/repo/file", hostId: "remote", sessionId: "session" };
  await fileDocumentIO.read(target);
  expect(sshReadFile).toHaveBeenCalledWith({ id: "session", connectOpts: undefined, path: target.path });
  useStore.setState({ sshHosts: [{ id: "remote", name: "Remote", host: "current", user: "dev", port: 22, auth: "auto" }] });
  await fileDocumentIO.findCandidates(target);
  await fileDocumentIO.write(target, "new");
  expect(sshFindFileCandidates).toHaveBeenCalledWith({ id: "session", connectOpts: { host: "current" }, path: target.path });
  expect(sshWriteFile).toHaveBeenCalledWith({ id: "session", connectOpts: { host: "current" }, path: target.path, content: "new" });
  const key = fileDraftKey(target);
  expect(fileDraftKey({ ...target, sessionId: "reconnected" })).toBe(key);
  const draft = { content: "retained", base: "base", token: "token" };
  await fileDocumentIO.writeDraft(key, draft);
  await fileDocumentIO.readDraft(key);
  await fileDocumentIO.removeDraft(key, "token");
  expect(writeFileDraft).toHaveBeenCalledWith(key, draft);
  expect(readFileDraft).toHaveBeenCalledWith(key);
  expect(removeFileDraft).toHaveBeenCalledWith(key, "token");
  expect(writeFile).not.toHaveBeenCalled();
});

it("reads presented local files through the streaming read and leaves everything else to the pane IO", async () => {
  const local = { source: "local" as const, path: "/work/screen recording.mp4" };
  await presentedFileDocumentIO.read(local);
  expect(readPresentedFile).toHaveBeenCalledWith(local.path);
  expect(readFile).not.toHaveBeenCalled();
  await presentedFileDocumentIO.findCandidates(local);
  await presentedFileDocumentIO.write(local, "text");
  expect(findFileCandidates).toHaveBeenCalledWith(local.path);
  expect(writeFile).toHaveBeenCalledWith(local.path, "text");
  useStore.setState({ sshHosts: [] });
  const remote = { source: "ssh" as const, path: "/srv/clip.mp4", hostId: "remote", sessionId: "session" };
  await presentedFileDocumentIO.read(remote);
  expect(sshReadFile).toHaveBeenCalledWith({ id: "session", connectOpts: undefined, path: remote.path });
  expect(readPresentedFile).toHaveBeenCalledTimes(1);
});

it("says why an unsaved edit can't be kept, and that one is too large, with what to do (#4123)", () => {
  fileDocumentIO.notify("notKept", "file_draft_too_large");
  expect(showErrorToast).toHaveBeenLastCalledWith(t("panels.fileViewer.draftTooLarge"));
  fileDocumentIO.notify("notKept", "No space left on device");
  expect(showErrorToast).toHaveBeenLastCalledWith(t("panels.fileViewer.draftNotKept", { error: "No space left on device" }));
});

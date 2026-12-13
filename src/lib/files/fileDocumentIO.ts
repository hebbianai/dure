import type { FileTarget } from "@/lib/files/fileTarget";
import { readFile, readPresentedFile, sshReadFile, writeFile, sshWriteFile, findFileCandidates, sshFindFileCandidates, hostToOpts } from "@/lib/ipc";
import type { FileDocumentIO } from "@/lib/files/fileDocument";
import { useStore } from "@/store";
import { t } from "@/lib/i18n";
import { sshFailureText } from "@/lib/ssh/sshHostRefusal";
import { showErrorToast, showToast } from "@/lib/toast";

function connection(target: FileTarget) {
  const host = useStore.getState().sshHosts.find((host) => host.id === target.hostId);
  return { id: target.sessionId, connectOpts: host ? hostToOpts(host) : undefined };
}

/** Native routing and retained drafts are the document model's only external ports. */
export const fileDocumentIO: FileDocumentIO = {
  read: (target) => target.source === "local" ? readFile(target.path) : sshReadFile({ ...connection(target), path: target.path }),
  findCandidates: (target) => target.source === "local" ? findFileCandidates(target.path) : sshFindFileCandidates({ ...connection(target), path: target.path }),
  write: (target, content) => target.source === "local" ? writeFile(target.path, content) : sshWriteFile({ ...connection(target), path: target.path, content }),
  readDraft: (key) => useStore.getState().fileDrafts[key],
  writeDraft: (key, content) => useStore.getState().setFileDraft(key, content),
  notify(event, error) {
    if (event === "restored") showToast(t("panels.fileViewer.restoredUnsavedEdits"), 4000);
    if (event === "saved") showToast(t("common.saved"), 1500);
    if (event === "saveFailed") {
      void sshFailureText(error).then((text) => showErrorToast(t("common.saveFailed", { error: text })));
    }
  },
};

/** The presentation window streams the video or PDF it shows instead of
 * reading its bytes; drafts, saving and other files behave as in a pane. */
export const presentedFileDocumentIO: FileDocumentIO = {
  ...fileDocumentIO,
  read: (target) => target.source === "local" ? readPresentedFile(target.path) : fileDocumentIO.read(target),
};

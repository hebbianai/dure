import type { FileTarget } from "@/lib/files/fileTarget";
import { readFile, readPresentedFile, sshReadFile, writeFile, sshWriteFile, findFileCandidates, sshFindFileCandidates, hostToOpts } from "@/lib/ipc";
import type { FileDocumentIO } from "@/lib/files/fileDocument";
import { readFileDraft, removeFileDraft, writeFileDraft } from "@/lib/ipc/fileDrafts";
import { useStore } from "@/store";
import { t } from "@/lib/i18n";
import { showSshFailureToast } from "@/lib/ssh/sshFailureToast";
import { showErrorToast, showToast } from "@/lib/toast";

function connection(target: FileTarget) {
  const host = useStore.getState().sshHosts.find((host) => host.id === target.hostId);
  return { id: target.sessionId, connectOpts: host ? hostToOpts(host) : undefined };
}

/** Native routing and kept drafts are the document model's only external ports. */
export const fileDocumentIO: FileDocumentIO = {
  read: (target) => target.source === "local" ? readFile(target.path) : sshReadFile({ ...connection(target), path: target.path }),
  findCandidates: (target) => target.source === "local" ? findFileCandidates(target.path) : sshFindFileCandidates({ ...connection(target), path: target.path }),
  write: (target, content) => target.source === "local" ? writeFile(target.path, content) : sshWriteFile({ ...connection(target), path: target.path, content }),
  readDraft: readFileDraft,
  writeDraft: writeFileDraft,
  removeDraft: removeFileDraft,
  notify(event, error) {
    if (event === "restored") showToast(t("panels.fileViewer.restoredUnsavedEdits"), 4000);
    if (event === "saved") showToast(t("common.saved"), 1500);
    if (event === "notKept") {
      const reason = String(error);
      showErrorToast(reason.includes("file_draft_too_large") ? t("panels.fileViewer.draftTooLarge") : t("panels.fileViewer.draftNotKept", { error: reason }));
    }
    if (event === "notRestored") showErrorToast(t("panels.fileViewer.draftNotRestored", { error: String(error) }));
    if (event === "saveFailed") {
      void showSshFailureToast(error, (detail) => t("common.saveFailed", { error: detail }));
    }
  },
};

/** The presentation window streams the video or PDF it shows instead of
 * reading its bytes; drafts, saving and other files behave as in a pane. */
export const presentedFileDocumentIO: FileDocumentIO = {
  ...fileDocumentIO,
  read: (target) => target.source === "local" ? readPresentedFile(target.path) : fileDocumentIO.read(target),
};

import { sha256Hex } from "@/lib/platform/sha256";
import { fileDraftKey, type FileTarget } from "@/lib/files/fileTarget";
import type { FileDraft } from "@/lib/ipc/fileDrafts";
import type { FileContent } from "@/lib/ipc/files";
import { createValueStore } from "@/lib/state/broadcast";
import { createAutoSaveScheduler, type AutoSaveScheduler } from "@/lib/settings/autoSave";
import { fileMatchesDeletion, type FileDeletionNotice } from "@/lib/files/fileDeletionEvents";
import { registerWindowWorkCheckpoint } from "@/lib/persistence/windowWorkCheckpoint";
import { settleWithin } from "@/lib/scheduling/settleWithin";

export interface FileDocumentIO {
  read(target: FileTarget): Promise<FileContent>;
  findCandidates(target: FileTarget): Promise<string[]>;
  write(target: FileTarget, content: string): Promise<number>;
  readDraft(key: string): Promise<FileDraft | null>;
  writeDraft(key: string, draft: FileDraft): Promise<void>;
  removeDraft(key: string, token: string): Promise<void>;
  notify(event: "restored" | "saved" | "saveFailed" | "notKept" | "notRestored", error?: unknown): void;
}
interface DocumentState {
  path: string;
  file: FileContent | null;
  draft: string | null;
  restoredDraft: boolean;
  /** The file is no longer the one the edit was started from. The person sees
   * both and chooses; until then nothing is saved. */
  diskChanged: boolean;
  candidates: string[];
  loading: boolean;
  saving: boolean;
  error: string | null;
}

export function isTextFile(file: FileContent): boolean {
  return file.kind === "text" || file.kind === "markdown";
}
export function canEditFile(file: FileContent | null): file is FileContent {
  return file !== null && isTextFile(file) && !file.truncated;
}
export function documentIsDirty(state: Pick<DocumentState, "file" | "draft">): boolean {
  return state.file !== null && state.draft !== null && state.draft !== state.file.content;
}

/** How long an edit may be in this window's memory only. */
const KEEP_AFTER_MS = 500;
const digest = (value: string) => sha256Hex(new TextEncoder().encode(value));

/** A document that opens reads the copy only after the one that closed wrote it. */
const turns = new Map<string, Promise<unknown>>();
function inTurn<T>(key: string, act: () => Promise<T>, line: Map<string, Promise<unknown>> = turns): Promise<T> {
  const turn = (line.get(key) ?? Promise.resolve()).then(act, act);
  line.set(key, turn);
  const done = () => { if (line.get(key) === turn) line.delete(key); };
  turn.then(done, done);
  return turn;
}
/** Resolves once no kept copy is being read, written or removed. */
export async function fileDraftsSettled(): Promise<void> {
  while (turns.size) await Promise.allSettled(turns.values());
}

/** Saves of one file have a line of their own: a slow one must hold up neither
 * the file's kept copies nor the opening that reads them. */
const saves = new Map<string, Promise<unknown>>();
/** Digests of what this window's last save of a file wrote, or tried to, and of
 * the newest text its document had then. */
const lastSaved = new Map<string, { content: string; newest: string }>();
/** The document of this window that opened a file last. */
const lastOpened = new Map<string, object>();
/** Longer than a save on a slow server may take before it is given up there:
 * a minute and the time its bytes need at 3 kB each second. */
const saveLimitMs = (content: string) => 180_000 + new TextEncoder().encode(content).length / 3;
/** Resolves when `save` itself has ended. One that never ends gives up its
 * turn after a while, so the file can be saved again. */
function saveInTurn(key: string, content: string, save: () => Promise<void>): Promise<void> {
  return new Promise((ended, failed) => {
    void inTurn(key, () => {
      const saving = save();
      saving.then(ended, failed);
      return settleWithin(saving, saveLimitMs(content), undefined);
    }, saves);
  });
}

/** One pane's document. Native operations keep their captured target after detach;
 * only this owner may advance its baseline, retain its draft or schedule its writer. */
export function createFileDocument(target: FileTarget, io: FileDocumentIO) {
  const identity = { ...target };
  const state = createValueStore<DocumentState>({
    path: identity.path, file: null, draft: null, restoredDraft: false, diskChanged: false,
    candidates: [], loading: true, saving: false, error: null,
  });
  const update = (patch: Partial<DocumentState>) => state.set({ ...state.get(), ...patch });
  const at = (path: string): FileTarget => ({ ...identity, path });
  let readRevision = 0;
  const triedPaths = new Set<string>();
  let pendingSave: Promise<void> | null = null;
  let failedContent: string | null = null;
  let detached = false;
  let autoSaveEnabled = false;
  let delayMs = 0;
  let scheduler: AutoSaveScheduler | null = null;
  let stopCheckpoint: (() => void) | undefined;
  let checkpointHolds = 0;
  /** The kept copy this document last read or wrote. Another window can have
   * replaced or removed it since. */
  let copy: (FileDraft & { key: string }) | null = null;
  /** While `diskChanged`: the base of the file the edit was started from. */
  let startedFrom = "";
  /** The kept edit this document opened with. */
  let restored: string | null = null;
  let copyTimer: ReturnType<typeof setTimeout> | undefined;
  let copyFailed = false;

  async function dropCopy(key: string) {
    if (copy?.key !== key) return;
    try {
      await io.removeDraft(key, copy.token);
      copy = null;
    } catch (error) {
      // Still known, so the next change tries again.
      console.warn("[files] an unsaved copy stayed", error);
    }
  }
  /** Makes the kept copy match the document as it is now: the unsaved edit, or
   * none. `last`: nothing keeps it later, so a copy this document already
   * wrote is written again if another window has removed it. */
  function keepCopy(last = false): Promise<void> {
    clearTimeout(copyTimer);
    copyTimer = undefined;
    const current = state.get();
    const { file, draft } = current;
    if (!canEditFile(file)) return Promise.resolve();
    const key = fileDraftKey(at(current.path));
    // A save that ends after closing: the file may be open again by now.
    const late = detached && !last;
    return inTurn(key, async () => {
      if (draft === null || !documentIsDirty(current)) return dropCopy(key);
      const base = current.diskChanged ? startedFrom : await digest(file.content);
      const mine = copy?.key === key ? copy : null;
      if (mine?.content === draft && mine.base === base && (!last || (await io.readDraft(key)))) return;
      // Whoever opened it since has replaced or discarded this edit.
      if (late && (await io.readDraft(key))?.token !== mine?.token) return;
      // The same words on a new base keep their name, so a document that
      // restored them can still remove them.
      const next = { content: draft, base, token: mine?.content === draft ? mine.token : crypto.randomUUID() };
      await io.writeDraft(key, next);
      copy = { key, ...next };
      copyFailed = false;
    });
  }
  /** Says once that an edit is not kept, until one is again. */
  function retainDraft(last = false): Promise<void> {
    return keepCopy(last).catch((error: unknown) => {
      if (!copyFailed) io.notify("notKept", error);
      copyFailed = true;
    });
  }
  function scheduleSave() {
    const current = state.get();
    if (!checkpointHolds && !detached && !current.diskChanged && !current.loading && !current.saving && documentIsDirty(current) && current.draft !== failedContent) scheduler?.schedule();
    else scheduler?.cancel();
  }

  /** `late`: closed since, and another save of this document ended first. */
  function save(late = false): Promise<void> {
    if (pendingSave) return pendingSave;
    if (checkpointHolds) return Promise.resolve();
    const current = state.get();
    if (current.saving || current.diskChanged || !canEditFile(current.file) || current.loading || !documentIsDirty(current)) return Promise.resolve();
    const { path } = current;
    let { file } = current;
    const content = current.draft!;
    const key = fileDraftKey(at(path));
    scheduler?.cancel();
    update({ saving: true });
    pendingSave = saveInTurn(key, content, async () => {
      try {
        // Whoever opened it since has replaced, saved or discarded this edit.
        if (late && lastOpened.get(key) !== identity && (await inTurn(key, () => io.readDraft(key)))?.token !== copy?.token) return;
        // A file that can't be read, such as a deleted one, is written again.
        const disk = await io.read(at(path)).catch(() => null);
        if (state.get().file !== file || state.get().path !== path) return;
        if (canEditFile(disk) && disk.content !== file.content && disk.content !== content) {
          const before = lastSaved.get(key);
          const [base, found, opened] = await Promise.all([file.content, disk.content, restored ?? ""].map(digest));
          if (state.get().file !== file || state.get().path !== path) return;
          if (restored === null || before?.content !== found || before.newest !== opened) {
            startedFrom = base;
            update({ file: disk, diskChanged: true });
            void retainDraft();
            return;
          }
          // The save before this one wrote an earlier state of the edit this
          // document opened with: no change from outside.
          file = disk;
          update({ file });
        }
        await io.write(at(path), content);
        if (state.get().file !== file || state.get().path !== path) return;
        failedContent = null;
        update({
          file: { ...file, content, size: new TextEncoder().encode(content).length },
          draft: state.get().draft === content ? null : state.get().draft,
        });
        void retainDraft();
        if (!detached) io.notify("saved");
      } catch (error) {
        if (state.get().file !== file || state.get().path !== path) return;
        failedContent = content;
        if (!detached) io.notify("saveFailed", error);
      } finally {
        pendingSave = null;
        update({ saving: false });
        if (detached) void retainDraft();
        else scheduleSave();
      }
      const [wrote, newest] = await Promise.all([content, state.get().draft ?? content].map(digest));
      lastSaved.set(key, { content: wrote, newest });
    });
    return pendingSave;
  }

  async function load(path = state.get().path, discardDraft = false) {
    const ticket = ++readRevision;
    scheduler?.cancel();
    failedContent = null;
    if (!discardDraft) void retainDraft();
    if (path !== state.get().path) update({ path, file: null, draft: null, diskChanged: false });
    update({ loading: true, error: null, candidates: [], restoredDraft: false });
    // Refresh observes the completed write, never a pre-write disk snapshot.
    await pendingSave;
    while (ticket === readRevision) {
      const reading = at(path);
      const key = fileDraftKey(reading);
      try {
        // The copy first: a window that saves in between leaves the file with
        // the copy's words, never an older file that looks unedited.
        const found = discardDraft ? null : await inTurn(key, () => io.readDraft(key)).catch((error: unknown) => {
          // The file itself still opens.
          io.notify("notRestored", error);
          return null;
        });
        if (ticket !== readRevision) return;
        const file = await io.read(reading);
        const base = found ? await digest(file.content) : "";
        if (ticket !== readRevision) return;
        if (discardDraft) {
          clearTimeout(copyTimer);
          copyTimer = undefined;
          void inTurn(key, () => dropCopy(key));
        }
        const kept = found && canEditFile(file) ? found : null;
        if (kept) copy = { key, ...kept };
        const draft = kept && kept.content !== file.content ? kept.content : null;
        if (kept && draft === null) void inTurn(key, () => dropCopy(key));
        const diskChanged = kept !== null && draft !== null && kept.base !== base;
        if (kept) startedFrom = kept.base;
        restored = draft;
        lastOpened.set(key, identity);
        update({ path, file, draft, diskChanged, loading: false, restoredDraft: draft !== null });
        if (draft !== null && !diskChanged) io.notify("restored");
        scheduleSave();
        return;
      } catch (error) {
        if (ticket !== readRevision) return;
        if (!triedPaths.has(path)) {
          triedPaths.add(path);
          const candidates = await io.findCandidates(reading).catch(() => []);
          if (ticket !== readRevision) return;
          if (candidates.length === 1 && !triedPaths.has(candidates[0])) {
            path = candidates[0];
            update({ path, file: null, draft: null });
            continue;
          }
          if (candidates.length > 1) {
            update({ candidates, loading: false });
            return;
          }
        }
        update({ error: String(error), loading: false });
        return;
      }
    }
  }

  return {
    getSnapshot: state.get,
    subscribe: state.subscribe,
    load,
    save: () => save(),
    change(draft: string) {
      if (!canEditFile(state.get().file) || state.get().loading || state.get().diskChanged) return;
      update({ draft });
      copyTimer ??= setTimeout(() => void retainDraft(), KEEP_AFTER_MS);
      scheduleSave();
    },
    /** Goes back to the file on disk, also as the answer to `diskChanged`. */
    revert() {
      failedContent = null;
      restored = null;
      update({ draft: null, diskChanged: false });
      void retainDraft();
      scheduler?.cancel();
    },
    /** The other answer to `diskChanged`: the edit goes on, on top of the file
     * as it is now. The file changes only when it is saved. */
    keepEdit() {
      update({ diskChanged: false });
      void retainDraft();
      scheduleSave();
    },
    configureAutoSave(enabled: boolean, delay: number) {
      if (enabled === autoSaveEnabled && delay === delayMs && (!enabled || scheduler)) return;
      scheduler?.dispose();
      autoSaveEnabled = enabled;
      delayMs = delay;
      failedContent = null;
      scheduler = enabled ? createAutoSaveScheduler({ delayMs: delay, onSave: () => { void save(); } }) : null;
      scheduleSave();
    },
    /** The file was opened again: show what is on disk now, unless that would
     * replace unsaved edits or a read or write is already under way. */
    reopened() {
      const current = state.get();
      if (detached || current.loading || current.saving || documentIsDirty(current)) return;
      void load(current.path);
    },
    deleted(deletion: FileDeletionNotice, error: string) {
      if (!fileMatchesDeletion(at(state.get().path), deletion)) return;
      readRevision++;
      scheduler?.cancel();
      clearTimeout(copyTimer);
      copyTimer = undefined;
      const key = fileDraftKey(at(state.get().path));
      void inTurn(key, () => dropCopy(key));
      update({ file: null, draft: null, diskChanged: false, candidates: [], loading: false, error });
    },
    attach() {
      detached = false;
      stopCheckpoint ??= registerWindowWorkCheckpoint(async () => {
        checkpointHolds++;
        scheduler?.cancel();
        let released = false;
        const resume = () => {
          if (released) return;
          released = true;
          checkpointHolds--;
          scheduleSave();
        };
        try {
          await pendingSave;
          const current = state.get();
          const drafts: [string, string][] = [];
          if (canEditFile(current.file) && documentIsDirty(current)) {
            // Only content-free fingerprints leave this document owner.
            drafts.push(await Promise.all([digest(fileDraftKey(at(current.path))), digest(current.draft!)]));
            if (state.get().draft !== current.draft || state.get().path !== current.path) throw new Error("app_restart_documents_changed");
          }
          // Closed meanwhile, it kept its edit then, and the file may be open again.
          await keepCopy(!detached);
          return Object.assign(resume, { drafts });
        } catch (error) {
          resume();
          throw error;
        }
      });
      void load();
    },
    async detach() {
      detached = true;
      stopCheckpoint?.();
      stopCheckpoint = undefined;
      readRevision++;
      // Closing loses what is not kept, so a failure is said again here.
      copyFailed = false;
      const retained = retainDraft(true);
      scheduler?.dispose();
      scheduler = null;
      if (autoSaveEnabled && (pendingSave || state.get().draft !== failedContent)) {
        await save();
        // No more edits arrive after close; at most one final newer draft remains.
        if (detached && documentIsDirty(state.get()) && state.get().draft !== failedContent) await save(true);
      }
      await retained;
    },
  };
}

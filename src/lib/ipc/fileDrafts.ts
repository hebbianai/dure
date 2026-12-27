import { invoke } from "@tauri-apps/api/core";

/** An unsaved edit, kept on this computer until the person saves or discards
 * it (`src-tauri/src/file_drafts.rs`). */
export interface FileDraft {
	content: string;
	/** SHA-256 of the file the edit was started from. */
	base: string;
	/** Names this write: a copy another window wrote since is not removed. */
	token: string;
}

export const readFileDraft = (key: string) =>
	invoke<FileDraft | null>("file_draft_read", { key });

export const writeFileDraft = (key: string, draft: FileDraft) =>
	invoke<void>("file_draft_write", { key, draft });

export const removeFileDraft = (key: string, token: string) =>
	invoke<void>("file_draft_remove", { key, token });

/** Removes every copy at or under `scope`, but none at or under `except`. */
export const removeFileDraftsUnder = (scope: string, except: string[] = []) =>
	invoke<void>("file_drafts_remove_under", { scope, except });

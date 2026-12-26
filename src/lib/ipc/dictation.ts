// ipc/dictation — speech to text in the composer (src-tauri/src/dictation.rs).
//
// Invoke wrappers only. What the composer does with them is in
// src/lib/dictation, behind a provider it can be handed another of.
import { invoke } from "@tauri-apps/api/core";

export interface DictationStatusWire {
	model: "missing" | "downloading" | "ready";
	/** About how long the model's file is. */
	modelBytes: number;
	receivedBytes: number;
	/** The code of what stopped the last download. */
	downloadFailure: string | null;
	recording: boolean;
	/** How loud the microphone is now, 0 to 1. */
	level: number;
}

export interface DictationTranscriptWire {
	text: string;
	/** The language that was heard, as its code (`ko`, `en`). */
	language: string | null;
}

export const dictationStatus = () => invoke<DictationStatusWire>("dictation_status");

/** Starts the download and returns at once; `dictationStatus` says how far it is. */
export const dictationModelDownload = () => invoke<void>("dictation_model_download");

export const dictationStart = () => invoke<void>("dictation_start");

export const dictationCancel = () => invoke<void>("dictation_cancel");

/** Stops the recording and resolves with what was said. */
export const dictationFinish = () => invoke<DictationTranscriptWire>("dictation_finish");

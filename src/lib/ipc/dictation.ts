// ipc/dictation — speech to text in the composer (src-tauri/src/dictation.rs).
//
// Invoke wrappers only. What the composer does with them is in
// src/lib/dictation, behind a provider it can be handed another of.
import { invoke } from "@tauri-apps/api/core";

export interface DictationWords {
	settled: string;
	provisional: string;
}

export interface DictationStatusWire {
	/** Only the window and turn following this recording receive its words. */
	words?: DictationWords | null;
	model: "missing" | "downloading" | "ready";
	/** How long the model's file is. */
	modelBytes: number;
	/** Whether speech is read on a graphics chip, which is much faster. */
	onGraphicsChip: boolean;
	receivedBytes: number;
	/** The code of what stopped the last download. */
	downloadFailure: string | null;
	/** The recording that is going on, as `dictationStart` named it. */
	recording: number | null;
	/** How loud the microphone is now, 0 to 1. */
	level: number;
	/** Why that recording hears nothing more: it is as long as one may be, or
	 * its microphone is gone. */
	ended: "full" | "gone" | null;
}

export interface DictationTranscriptWire {
	text: string;
	/** The language that was heard, as its code (`ko`, `en`). */
	language: string | null;
}

export const dictationStatus = (turn?: number) => invoke<DictationStatusWire>("dictation_status", { turn });

/** Starts the download and returns at once; `dictationStatus` says how far it is. */
export const dictationModelDownload = () => invoke<void>("dictation_model_download");

/** Opens the microphone and resolves once it listens. The caller makes up the
 * recording's number, `turn`, and can end it by that at any moment. */
export const dictationStart = (turn: number) => invoke<void>("dictation_start", { turn });

export const dictationCancel = (turn: number) => invoke<void>("dictation_cancel", { turn });

/** Stops the recording and resolves with what was said. */
export const dictationFinish = (turn: number) =>
	invoke<DictationTranscriptWire>("dictation_finish", { turn });

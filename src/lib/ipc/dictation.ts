// ipc/dictation — speech to text in the composer (src-tauri/src/dictation.rs).
//
// Invoke wrappers only. What the composer does with them is in
// src/lib/dictation, behind a provider it can be handed another of.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export interface DictationWords {
	settled: string;
	provisional: string;
}

export type FasterModelWire = Pick<DictationModelEntryWire, "id" | "bytes" | "installed"> &
	Partial<Pick<DictationModelEntryWire, "downloading" | "receivedBytes" | "downloadFailure">>;

export interface DictationStatusWire {
	/** The next step down for this composer's current reading, if available. */
	fasterModel?: FasterModelWire | null;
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

export interface DictationModelEntryWire {
	id: string;
	fileName: string;
	isDefault: boolean;
	bytes: number;
	installed: boolean;
	downloading: boolean;
	receivedBytes: number;
	downloadFailure: string | null;
}

export interface DictationModelsStateWire {
	supported: boolean;
	onGraphicsChip: boolean;
	busy: boolean;
	recordingModelId?: string | null;
	activeModelId: string;
	models: DictationModelEntryWire[];
}

const DICTATION_MODELS_EVENT = "dictation:models-changed";

export const dictationStatus = (turn?: number) => invoke<DictationStatusWire>("dictation_status", { turn });

/** Lists every supported local speech model and its installed/download state. */
export const dictationModels = () => invoke<DictationModelsStateWire>("dictation_models");

/** Switches the active speech model to one already installed on this computer. */
export const dictationModelSelect = (modelId: string) =>
	invoke<DictationModelsStateWire>("dictation_model_select", { modelId });

/** Removes an installed speech model that is not currently in use or downloading. */
export const dictationModelRemove = (modelId: string) =>
	invoke<DictationModelsStateWire>("dictation_model_remove", { modelId });

/** Starts the download and returns at once; `dictationStatus` and
 * `dictationModels` say how far it is. When `modelId` is omitted, fetches the
 * active model. For a slow reading, omitting the ID only permits selecting
 * the installed alternative, never starting an unannounced download. */
export function dictationModelDownload(modelId?: string, fasterForTurn?: number) {
	if (fasterForTurn !== undefined) {
		return invoke<void>("dictation_model_download", { modelId, fasterForTurn });
	}
	return modelId === undefined
		? invoke<void>("dictation_model_download")
		: invoke<void>("dictation_model_download", { modelId });
}

/** Cancels an in-progress model download, leaving the previous model ready. */
export const dictationModelDownloadCancel = () => invoke<void>("dictation_model_download_cancel");

/** Subscribes to native model/download changes across windows. */
export function onDictationModelsChanged(onChange: () => void): () => void {
	let active = true;
	let unlisten: (() => void) | null = null;
	void listen(DICTATION_MODELS_EVENT, () => {
		if (active) onChange();
	})
		.then((stop) => {
			if (!active) stop();
			else unlisten = stop;
		})
		.catch(() => undefined);
	return () => {
		active = false;
		unlisten?.();
	};
}

/** Opens the microphone and resolves once it listens. The caller makes up the
 * recording's number, `turn`, and can end it by that at any moment. */
export const dictationStart = (turn: number) => invoke<void>("dictation_start", { turn });

export const dictationCancel = (turn: number) => invoke<void>("dictation_cancel", { turn });

/** Stops the recording and resolves with what was said. */
export const dictationFinish = (turn: number) =>
	invoke<DictationTranscriptWire>("dictation_finish", { turn });

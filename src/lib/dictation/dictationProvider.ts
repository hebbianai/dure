import {
	dictationCancel,
	dictationFinish,
	dictationModelDownload,
	dictationStart,
	dictationStatus,
	type DictationStatusWire,
	type DictationTranscriptWire,
	type FasterModelWire,
} from "@/lib/ipc/dictation";

export type DictationStatus = DictationStatusWire;

/** What turns speech into text for a composer. The composer knows this
 * shape and nothing behind it: the one in use reads speech on this computer,
 * and another (a different engine, a service) takes its place by being
 * handed to `useDictation`. A failure rejects with a code from
 * `dictationFailure`. */
export interface DictationProvider {
	/** Whether this app can dictate at all; a composer without it shows no
	 * control. */
	available(): boolean;
	status(turn?: number): Promise<DictationStatus>;
	/** Starts fetching what `status` reports as missing and resolves at
	 * once; `status` says how far it is. */
	prepare(): Promise<void>;
	/** Selects or starts downloading the offered model for future recordings. */
	chooseFasterModel?(turn: number, model: FasterModelWire): Promise<void>;
	/** Opens the microphone, for a recording the others name by the same
	 * number. Rejects with model_missing before opening if the model is
	 * absent or still downloading. A cancel can end an opening turn. */
	start(turn: number): Promise<void>;
	cancel(turn: number): Promise<void>;
	finish(turn: number): Promise<DictationTranscriptWire>;
}

/** Speech read by the desktop app itself. A page with no app behind it (a
 * browser build) has none. */
export const nativeDictation: DictationProvider = {
	available: () => "__TAURI_INTERNALS__" in globalThis,
	status: dictationStatus,
	prepare: dictationModelDownload,
	chooseFasterModel: (turn, model) => dictationModelDownload(model.installed ? undefined : model.id, turn),
	start: dictationStart,
	cancel: dictationCancel,
	finish: dictationFinish,
};

import { downloadPercent } from "@/lib/dictation/dictationText";
import type { DictationModelEntryWire, DictationModelsStateWire } from "@/lib/ipc/dictation";

export interface DictationModelMeta {
	/** Human-readable model name shown in Settings. */
	name: string;
	/** Translation key describing the measured speed and recognition tradeoff. */
	tradeoffKey: string;
}

const KNOWN_MODELS: Record<string, DictationModelMeta> = {
	"whisper-base-q5_1": {
		name: "Whisper Base (q5_1)",
		tradeoffKey: "settings.general.dictation.model.base.tradeoff",
	},
	"whisper-small-q5_1": {
		name: "Whisper Small (q5_1)",
		tradeoffKey: "settings.general.dictation.model.small.tradeoff",
	},
	"whisper-large-v3-turbo-q5_0": {
		name: "Whisper Large v3 Turbo (q5_0)",
		tradeoffKey: "settings.general.dictation.model.turbo.tradeoff",
	},
	"whisper-large-v3-q5_0": {
		name: "Whisper Large v3 (q5_0)",
		tradeoffKey: "settings.general.dictation.model.large.tradeoff",
	},
};

export function dictationModelMeta(id: string): DictationModelMeta {
	return (
		KNOWN_MODELS[id] ?? {
			name: id,
			tradeoffKey: "settings.general.dictation.model.unknown.tradeoff",
		}
	);
}

type DictationModelStateKind = "active" | "installed" | "downloading" | "not_downloaded";
type DictationModelActionKind = "none" | "use" | "download" | "download_and_use" | "retry" | "cancel";

export interface DictationModelRowView {
	active: boolean;
	stateKind: DictationModelStateKind;
	percent: number;
	actionKind: DictationModelActionKind;
	actionDisabled: boolean;
	previousModelKept: boolean;
}

export function hasActiveModelDownload(state: DictationModelsStateWire | null): boolean {
	return state?.models.some((model) => model.downloading) ?? false;
}

export function hasInstalledActiveModel(state: DictationModelsStateWire): boolean {
	return state.models.some((model) => model.id === state.activeModelId && model.installed);
}

/** Derives one row's state and available action from authoritative native state. */
export function describeDictationModelRow(
	entry: DictationModelEntryWire,
	state: Pick<DictationModelsStateWire, "activeModelId" | "models">,
): DictationModelRowView {
	const active = entry.id === state.activeModelId;
	const anyDownloading = state.models.some((model) => model.downloading);
	const installedActive = state.models.some((model) => model.id === state.activeModelId && model.installed);
	const percent = entry.downloading
		? downloadPercent({ modelBytes: entry.bytes, receivedBytes: entry.receivedBytes })
		: 0;

	const stateKind: DictationModelStateKind = entry.downloading
		? "downloading"
		: active && entry.installed
			? "active"
			: entry.installed
				? "installed"
				: "not_downloaded";

	const actionKind: DictationModelActionKind = entry.downloading
		? "cancel"
		: active && entry.installed
			? "none"
			: entry.installed
				? "use"
				: entry.downloadFailure
					? "retry"
					: active
						? "download"
						: "download_and_use";

	// Switching between already-installed models stays available while another
	// model downloads; only starting a second concurrent download is disabled.
	const actionDisabled = anyDownloading && !entry.downloading && !entry.installed;

	return {
		active,
		stateKind,
		percent,
		actionKind,
		actionDisabled,
		previousModelKept: Boolean(entry.downloadFailure) && installedActive && !active,
	};
}

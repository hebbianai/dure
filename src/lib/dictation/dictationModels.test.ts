import { describe, expect, it } from "vitest";
import {
	describeDictationModelRow,
	dictationModelMeta,
	dictationModelSettingError,
	hasActiveModelDownload,
	hasInstalledActiveModel,
} from "@/lib/dictation/dictationModels";
import { t } from "@/lib/i18n";
import type { DictationModelEntryWire, DictationModelsStateWire } from "@/lib/ipc/dictation";

function entry(overrides: Partial<DictationModelEntryWire> & { id: string }): DictationModelEntryWire {
	return {
		isDefault: false,
		bytes: 574_041_195,
		installed: false,
		downloading: false,
		receivedBytes: 0,
		downloadFailure: null,
		...overrides,
	};
}

describe("dictationModels", () => {
	it("maps every supported Whisper model ID to a display name and tradeoff key", () => {
		for (const id of [
			"whisper-base-q5_1",
			"whisper-small-q5_1",
			"whisper-large-v3-turbo-q5_0",
			"whisper-large-v3-q5_0",
		]) {
			const meta = dictationModelMeta(id);
			expect(meta.name).toContain("Whisper");
			expect(meta.tradeoffKey).toMatch(/^settings\.general\.dictation\.model\./);
		}
		expect(dictationModelMeta("future-model").name).toBe("future-model");
	});

	it("shows active default as ready, installed alternatives as instant Use, and uninstalled choices as Download & use", () => {
		const models = [
			entry({ id: "whisper-small-q5_1", bytes: 190_085_487, installed: true }),
			entry({ id: "whisper-large-v3-turbo-q5_0", isDefault: true, installed: true }),
			entry({ id: "whisper-large-v3-q5_0", bytes: 1_081_140_203, installed: false }),
		];
		const state = { activeModelId: "whisper-large-v3-turbo-q5_0", models };

		expect(describeDictationModelRow(models[0], state)).toEqual({
			active: false,
			stateKind: "installed",
			percent: 0,
			actionKind: "use",
			actionDisabled: false,
			previousModelKept: false,
		});
		expect(describeDictationModelRow(models[1], state)).toEqual({
			active: true,
			stateKind: "active",
			percent: 0,
			actionKind: "none",
			actionDisabled: false,
			previousModelKept: false,
		});
		expect(describeDictationModelRow(models[2], state)).toEqual({
			active: false,
			stateKind: "not_downloaded",
			percent: 0,
			actionKind: "download_and_use",
			actionDisabled: false,
			previousModelKept: false,
		});
	});

	it("keeps installed models switchable while another model downloads, and blocks a second concurrent download", () => {
		const models = [
			entry({ id: "whisper-small-q5_1", bytes: 190_085_487, installed: true }),
			entry({ id: "whisper-large-v3-turbo-q5_0", isDefault: true, installed: true }),
			entry({
				id: "whisper-large-v3-q5_0",
				bytes: 1_000_000,
				installed: false,
				downloading: true,
				receivedBytes: 420_000,
			}),
			entry({ id: "other-uninstalled", bytes: 500_000, installed: false }),
		];
		const state: DictationModelsStateWire = {
			supported: true,
			onGraphicsChip: true,
			busy: false,
			activeModelId: "whisper-large-v3-turbo-q5_0",
			models,
		};

		expect(hasActiveModelDownload(state)).toBe(true);
		expect(hasInstalledActiveModel(state)).toBe(true);
		expect(describeDictationModelRow(models[0], state)).toMatchObject({
			actionKind: "use",
			actionDisabled: false,
		});
		expect(describeDictationModelRow(models[2], state)).toMatchObject({
			stateKind: "downloading",
			percent: 42,
			actionKind: "cancel",
			actionDisabled: false,
		});
		expect(describeDictationModelRow(models[3], state)).toMatchObject({
			actionKind: "download_and_use",
			actionDisabled: true,
		});
	});

	it("offers Retry on a failed download and notes that the previous installed model stays ready", () => {
		const models = [
			entry({ id: "whisper-large-v3-turbo-q5_0", isDefault: true, installed: true }),
			entry({
				id: "whisper-large-v3-q5_0",
				bytes: 1_081_140_203,
				installed: false,
				downloadFailure: "model_download_failed",
			}),
		];
		const state = { activeModelId: "whisper-large-v3-turbo-q5_0", models };

		expect(describeDictationModelRow(models[1], state)).toMatchObject({
			active: false,
			stateKind: "not_downloaded",
			actionKind: "retry",
			actionDisabled: false,
			previousModelKept: true,
		});
	});

	it("offers Download on the active default when nothing is installed yet", () => {
		const models = [
			entry({ id: "whisper-large-v3-turbo-q5_0", isDefault: true, installed: false }),
			entry({ id: "whisper-small-q5_1", bytes: 190_085_487, installed: false }),
		];
		const state = { activeModelId: "whisper-large-v3-turbo-q5_0", models };

		expect(describeDictationModelRow(models[0], state)).toMatchObject({
			active: true,
			stateKind: "not_downloaded",
			actionKind: "download",
		});
		expect(describeDictationModelRow(models[1], state)).toMatchObject({
			active: false,
			stateKind: "not_downloaded",
			actionKind: "download_and_use",
		});
	});

	it("uses Settings-specific error text for missing files and save failures", () => {
		expect(dictationModelSettingError("model_missing")).toBe(
			t("settings.general.dictation.error.modelMissing"),
		);
		expect(dictationModelSettingError("model_choice_save_failed")).toBe(
			t("settings.general.dictation.error.saveFailed"),
		);
		expect(dictationModelSettingError("model_corrupt")).toBe(
			t("agents.chat.dictation.failure.corrupt"),
		);
	});
});

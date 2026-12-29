// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { DictationModelSection } from "@/components/settings/DictationModelSection";
import { currentLang, setLang, t } from "@/lib/i18n";
import type { DictationModelsStateWire } from "@/lib/ipc/dictation";
import { focusByKeyboard, pressKey } from "@/test/keyboardFocus";
import { hoverHint } from "@/test/tooltip";

const ipc = vi.hoisted(() => ({
	state: null as DictationModelsStateWire | null,
	calls: [] as string[],
	listeners: new Set<() => void>(),
	selectError: null as string | null,
	downloadError: null as string | null,
	removeError: null as string | null,
}));

vi.mock("@/lib/ipc/dictation", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dictation")>()),
	dictationModels: async () => {
		ipc.calls.push("models");
		return ipc.state;
	},
	dictationModelSelect: async (modelId: string) => {
		ipc.calls.push(`select:${modelId}`);
		if (ipc.selectError) throw ipc.selectError;
		if (ipc.state) {
			ipc.state = { ...ipc.state, activeModelId: modelId };
		}
		return ipc.state;
	},
	dictationModelRemove: async (modelId: string) => {
		ipc.calls.push(`remove:${modelId}`);
		if (ipc.removeError) throw ipc.removeError;
		if (ipc.state) {
			ipc.state = {
				...ipc.state,
				models: ipc.state.models.map((model) =>
					model.id === modelId ? { ...model, installed: false } : model,
				),
			};
		}
		return ipc.state;
	},
	dictationModelDownload: async (modelId?: string) => {
		ipc.calls.push(`download:${modelId ?? ""}`);
		if (ipc.downloadError) throw ipc.downloadError;
		if (ipc.state && modelId) {
			ipc.state = {
				...ipc.state,
				models: ipc.state.models.map((model) =>
					model.id === modelId
						? { ...model, downloading: true, receivedBytes: 0, downloadFailure: null }
						: model,
				),
			};
		}
	},
	dictationModelDownloadCancel: async () => {
		ipc.calls.push("cancel");
		if (ipc.state) {
			ipc.state = {
				...ipc.state,
				models: ipc.state.models.map((model) => ({ ...model, downloading: false, receivedBytes: 0 })),
			};
		}
	},
	onDictationModelsChanged: (callback: () => void) => {
		ipc.listeners.add(callback);
		return () => {
			ipc.listeners.delete(callback);
		};
	},
}));

function baseState(overrides: Partial<DictationModelsStateWire> = {}): DictationModelsStateWire {
	return {
		supported: true,
		onGraphicsChip: true,
		busy: false,
		recordingModelId: null,
		activeModelId: "whisper-large-v3-turbo-q5_0",
		models: [
			{
				id: "whisper-base-q5_1",
				fileName: "ggml-base-q5_1.bin",
				isDefault: false,
				bytes: 59_707_625,
				installed: false,
				downloading: false,
				receivedBytes: 0,
				downloadFailure: null,
			},
			{
				id: "whisper-small-q5_1",
				fileName: "ggml-small-q5_1.bin",
				isDefault: false,
				bytes: 190_085_487,
				installed: true,
				downloading: false,
				receivedBytes: 0,
				downloadFailure: null,
			},
			{
				id: "whisper-large-v3-turbo-q5_0",
				fileName: "ggml-large-v3-turbo-q5_0.bin",
				isDefault: true,
				bytes: 574_041_195,
				installed: true,
				downloading: false,
				receivedBytes: 0,
				downloadFailure: null,
			},
			{
				id: "whisper-large-v3-q5_0",
				fileName: "ggml-large-v3-q5_0.bin",
				isDefault: false,
				bytes: 1_081_140_203,
				installed: false,
				downloading: false,
				receivedBytes: 0,
				downloadFailure: null,
			},
		],
		...overrides,
	};
}

const flush = async (ms = 0) => {
	await act(async () => {
		await vi.advanceTimersByTimeAsync(ms);
	});
};

describe("DictationModelSection", () => {
	beforeEach(() => {
		vi.useFakeTimers();
		ipc.calls = [];
		ipc.listeners.clear();
		ipc.selectError = null;
		ipc.downloadError = null;
		ipc.removeError = null;
		ipc.state = baseState();
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
	});

	afterEach(() => {
		cleanup();
		pressKey();
		vi.useRealTimers();
		Reflect.deleteProperty(globalThis, "__TAURI_INTERNALS__");
	});

	it("renders nothing outside the desktop app and never starts a silent download", async () => {
		Reflect.deleteProperty(globalThis, "__TAURI_INTERNALS__");
		const { container } = render(<DictationModelSection />);
		await flush();
		expect(container.firstChild).toBeNull();
		expect(ipc.calls).toEqual([]);
	});

	it("shows models, sizes, installed state, and switches between installed models without downloading", async () => {
		render(<DictationModelSection />);
		await flush();

		expect(ipc.calls).toEqual(["models"]);
		const baseRow = document.querySelector<HTMLElement>('[data-dictation-model="whisper-base-q5_1"]')!;
		const smallRow = document.querySelector<HTMLElement>('[data-dictation-model="whisper-small-q5_1"]')!;
		const turboRow = document.querySelector<HTMLElement>('[data-dictation-model="whisper-large-v3-turbo-q5_0"]')!;
		const largeRow = document.querySelector<HTMLElement>('[data-dictation-model="whisper-large-v3-q5_0"]')!;

		expect(baseRow.textContent).toContain("57 MB");
		expect(smallRow.textContent).toContain("181 MB");
		expect(turboRow.textContent).toContain("547 MB");
		expect(largeRow.textContent).toContain("1.0 GB");
		expect(turboRow.textContent).toContain(t("settings.general.dictation.state.active"));

		fireEvent.click(within(smallRow).getByRole("button", { name: t("settings.general.dictation.action.use") }));
		await flush();

		expect(ipc.calls).toEqual(["models", "select:whisper-small-q5_1"]);
		expect(smallRow.textContent).toContain(t("settings.general.dictation.state.active"));
	});

	it.each(["whisper-base-q5_1", "whisper-small-q5_1"])(
		"badges the CPU default %s separately from the installed selection", async (id) => {
			const previous = currentLang();
			onTestFinished(() => setLang(previous));
			setLang("en");
			ipc.state = baseState({
				onGraphicsChip: false,
				models: baseState().models.map((model) => ({ ...model, isDefault: model.id === id })),
			});
			render(<DictationModelSection />);
			await flush();
			const badge = screen.getByText(t("settings.general.dictation.badge.default"));
			expect(badge.closest("li")?.dataset.dictationModel).toBe(id);
			const active = screen.getByText(t("settings.general.dictation.state.active"));
			expect(active.closest("li")?.dataset.dictationModel).toBe("whisper-large-v3-turbo-q5_0");
			expect(screen.getByRole("list").textContent?.match(/default/gi)).toEqual(["Default"]);
		},
	);

	it("downloads explicitly, tracks progress until ready, and cancels cleanly", async () => {
		render(<DictationModelSection />);
		await flush();

		const largeRow = document.querySelector<HTMLElement>('[data-dictation-model="whisper-large-v3-q5_0"]')!;
		fireEvent.click(
			within(largeRow).getByRole("button", { name: t("settings.general.dictation.action.downloadAndUse") }),
		);
		await flush();

		expect(ipc.calls).toContain("download:whisper-large-v3-q5_0");
		ipc.state = {
			...ipc.state!,
			models: ipc.state!.models.map((model) =>
				model.id === "whisper-large-v3-q5_0"
					? { ...model, downloading: true, receivedBytes: Math.ceil(model.bytes / 2) }
					: model,
			),
		};
		await flush(600);
		expect(largeRow.textContent).toContain("50%");

		fireEvent.click(within(largeRow).getByRole("button", { name: t("common.cancel") }));
		await flush();
		expect(ipc.calls).toContain("cancel");
		expect(within(largeRow).getByRole("button", { name: t("settings.general.dictation.action.downloadAndUse") })).toBeTruthy();
	});

	it("shows a failed download inline with Retry while noting the active model stays ready", async () => {
		ipc.state = baseState({
			models: baseState().models.map((model) =>
				model.id === "whisper-large-v3-q5_0"
					? { ...model, downloadFailure: "model_corrupt" }
					: model,
			),
		});
		render(<DictationModelSection />);
		await flush();

		const largeRow = document.querySelector<HTMLElement>('[data-dictation-model="whisper-large-v3-q5_0"]')!;
		const alert = within(largeRow).getByRole("alert");
		expect(alert.textContent).toContain(t("agents.chat.dictation.failure.corrupt"));
		expect(alert.textContent).toContain(t("settings.general.dictation.previousKept"));
		expect(within(largeRow).getByRole("button", { name: t("common.retry") })).toBeTruthy();
	});

	it("shows a quiet status notice while dictation is active and disables downloads on unsupported CPUs", async () => {
		ipc.state = baseState({ busy: true });
		const view = render(<DictationModelSection />);
		await flush();
		expect(screen.getByRole("status").textContent).toBe(t("settings.general.dictation.busy"));

		view.unmount();
		ipc.state = baseState({ supported: false });
		render(<DictationModelSection />);
		await flush();
		expect(screen.getByRole("alert").textContent).toBe(t("agents.chat.dictation.failure.unsupported"));
		expect(screen.queryByRole("button")).toBeNull();
	});

	it("refreshes stale rows and shows Settings copy when a deleted model fails selection", async () => {
		render(<DictationModelSection />);
		await flush();

		const smallRow = document.querySelector<HTMLElement>('[data-dictation-model="whisper-small-q5_1"]')!;
		ipc.selectError = "model_missing";
		ipc.state = {
			...ipc.state!,
			models: ipc.state!.models.map((model) =>
				model.id === "whisper-small-q5_1" ? { ...model, installed: false } : model,
			),
		};

		fireEvent.click(within(smallRow).getByRole("button", { name: t("settings.general.dictation.action.use") }));
		await flush();

		expect(screen.getByRole("alert").textContent).toBe(t("settings.general.dictation.error.modelMissing"));
		expect(
			within(smallRow).getByRole("button", { name: t("settings.general.dictation.action.downloadAndUse") }),
		).toBeTruthy();
	});

	it("shows quiet Remove only on installed non-active models and removes unused files cleanly", async () => {
		render(<DictationModelSection />);
		await flush();

		const baseRow = document.querySelector<HTMLElement>('[data-dictation-model="whisper-base-q5_1"]')!;
		const smallRow = document.querySelector<HTMLElement>('[data-dictation-model="whisper-small-q5_1"]')!;
		const turboRow = document.querySelector<HTMLElement>('[data-dictation-model="whisper-large-v3-turbo-q5_0"]')!;

		// Names omit quantization suffixes and carry the exact file name in a tooltip.
		const turboName = within(turboRow).getByText("Whisper Large v3 Turbo");
		expect(turboRow.textContent).not.toContain("q5_0");
		expect(await hoverHint(turboName)).toContain("ggml-large-v3-turbo-q5_0.bin");
		fireEvent.pointerLeave(turboName, { pointerType: "mouse" });
		await flush(50);

		expect(
			within(turboRow).queryByRole("button", { name: t("settings.general.dictation.action.remove") }),
		).toBeNull();
		expect(
			within(baseRow).queryByRole("button", { name: t("settings.general.dictation.action.remove") }),
		).toBeNull();

		const removeButton = within(smallRow).getByRole("button", {
			name: t("settings.general.dictation.action.remove"),
		});
		focusByKeyboard(removeButton);
		expect(document.querySelector("[data-slot='tooltip-content']")?.textContent).toContain("181 MB");

		fireEvent.click(removeButton);
		await flush();

		expect(ipc.calls).toEqual(["models", "remove:whisper-small-q5_1"]);
		expect(
			within(smallRow).queryByRole("button", { name: t("settings.general.dictation.action.remove") }),
		).toBeNull();
		expect(
			within(smallRow).getByRole("button", { name: t("settings.general.dictation.action.downloadAndUse") }),
		).toBeTruthy();
	});

	it("refreshes rows and shows an error when removing a model in use is refused", async () => {
		render(<DictationModelSection />);
		await flush();

		const smallRow = document.querySelector<HTMLElement>('[data-dictation-model="whisper-small-q5_1"]')!;
		ipc.removeError = "model_in_use";
		ipc.state = baseState({ busy: true, recordingModelId: "whisper-small-q5_1" });
		fireEvent.click(
			within(smallRow).getByRole("button", { name: t("settings.general.dictation.action.remove") }),
		);
		await flush();

		expect(ipc.calls).toEqual(["models", "remove:whisper-small-q5_1", "models"]);
		expect(screen.getByRole("alert").textContent).toBe(t("settings.general.dictation.error.modelInUse"));
		expect(
			within(smallRow).queryByRole("button", { name: t("settings.general.dictation.action.remove") }),
		).toBeNull();
	});
});

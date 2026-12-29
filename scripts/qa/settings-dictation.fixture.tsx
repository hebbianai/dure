// Settings › Appearance & language › Dictation (#4965) over canned native
// model state. `?scene=` picks `<state>` or `<state>-ko` where state is:
// `ready` (default), `downloading`, `failed`, `fresh`, or `cpu` (Small by default, Turbo in use).
import { createRoot } from "react-dom/client";
import { InterfaceSettings } from "@/components/settings/GeneralPage";
import { PageTitle } from "@/components/settings/PageTitle";
import { TooltipProvider } from "@/components/ui/tooltip";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import type { DictationModelsStateWire } from "@/lib/ipc/dictation";
import "@/index.css";

const asked = new URLSearchParams(location.search).get("scene") ?? "ready";
const scene = asked.replace(/-ko$/, "");
const lang = asked.endsWith("-ko") ? "ko" : "en";
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;

const stateByScene: Record<string, DictationModelsStateWire> = {
	ready: {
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
	},
	downloading: {
		supported: true,
		onGraphicsChip: true,
		busy: true,
		recordingModelId: "whisper-large-v3-turbo-q5_0",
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
				downloading: true,
				receivedBytes: Math.floor(1_081_140_203 * 0.42),
				downloadFailure: null,
			},
		],
	},
	failed: {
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
				installed: false,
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
				downloadFailure: "model_download_failed",
			},
		],
	},
	fresh: {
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
				installed: false,
				downloading: false,
				receivedBytes: 0,
				downloadFailure: null,
			},
			{
				id: "whisper-large-v3-turbo-q5_0",
				fileName: "ggml-large-v3-turbo-q5_0.bin",
				isDefault: true,
				bytes: 574_041_195,
				installed: false,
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
	},
};

stateByScene.cpu = {
	...stateByScene.ready,
	onGraphicsChip: false,
	models: stateByScene.ready.models.map((model) => ({
		...model,
		isDefault: model.id === "whisper-small-q5_1",
	})),
};

const currentState = stateByScene[scene] ?? stateByScene.ready;
const bridge = (
	window as unknown as {
		__TAURI_INTERNALS__: {
			invoke(command: string, args?: Record<string, unknown>): Promise<unknown>;
		};
	}
).__TAURI_INTERNALS__;
const original = bridge.invoke.bind(bridge);
bridge.invoke = async (command, args = {}) => {
	if (command === "dictation_models") return currentState;
	return original(command, args);
};

const root = document.getElementById("root");
if (root) {
	createRoot(root).render(
		<TooltipProvider>
			<div className="h-screen overflow-y-auto bg-surface-terminal px-5 pt-4 pb-11 text-foreground sm:px-9">
				<div className="mx-auto flex max-w-2xl flex-col gap-6">
					<PageTitle title={t("settings.nav.appearance")} />
					<div>
						<InterfaceSettings />
					</div>
				</div>
			</div>
		</TooltipProvider>,
	);
}

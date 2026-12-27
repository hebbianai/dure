// Grok Build model catalog states (#4615) over the real launch controls and
// custom model dialog for `pnpm ui:capture`. `?scene=` selects:
// - `unsupported`: older CLI without a listing (notice + "Enter model name…")
// - `not-signed-in`: missing login notice (no custom model entry)
// - `dialog`: custom model dialog open with a typed model ID
// - `dialog-invalid`: custom model dialog showing inline validation error
// - `models-few`: Grok Build 2.x catalog with two models open
// - `models-many`: Grok Build 2.x catalog with many models open + effort pill
import { useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import {
	AgentLaunchSelectionSurfaceControls,
	useAgentLaunchSelectionOwner,
} from "@/components/agents/AgentLaunchSelectionControls";
import { CustomModelDialog } from "@/components/agents/CustomModelDialog";
import { TooltipProvider } from "@/components/ui/tooltip";
import type { AgentRuntimeLaunchSelectionView } from "@/lib/agents/agentRuntimeLaunchSelection";
import type { ProviderCatalogSource } from "@/lib/agents/providerModelCatalogSource";
import type { ObservedProviderModelV1 } from "@/lib/agents/providerModels";
import { setLang, t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { exposeQaHarnessGlobals } from "@/lib/qa/qaHarnessGlobals";
import { useStore } from "@/store";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "unsupported";
setLang("en");
exposeQaHarnessGlobals(window, useStore, undefined);
useStore.getState().setUiPrefs({ interfaceMode: "pro" });

const GROK_MODELS_FEW: readonly ObservedProviderModelV1[] = [
	{
		value: "grok-4.5",
		displayName: "Grok 4.5",
		isDefault: true,
		supportsEffort: true,
		supportedEffortLevels: ["low", "medium", "high"],
	},
	{
		value: "grok-4.5-fast",
		displayName: "Grok 4.5 Fast",
		supportsEffort: false,
		supportedEffortLevels: [],
	},
];

const GROK_MODELS_MANY: readonly ObservedProviderModelV1[] = [
	...GROK_MODELS_FEW,
	{
		value: "grok-4.2",
		displayName: "Grok 4.2",
		supportsEffort: true,
		supportedEffortLevels: ["low", "medium", "high"],
	},
	{
		value: "grok-4.2-mini",
		displayName: "Grok 4.2 Mini",
		supportsEffort: true,
		supportedEffortLevels: ["low", "high"],
	},
	{
		value: "grok-code-1",
		displayName: "Grok Code 1",
		supportsEffort: true,
		supportedEffortLevels: ["medium", "high"],
	},
	{
		value: "grok-3",
		displayName: "Grok 3",
		supportsEffort: false,
		supportedEffortLevels: [],
	},
];

function catalogSourceForScene(): ProviderCatalogSource {
	return {
		key: `fixture:grok:${scene}`,
		load: async () => {
			if (scene === "unsupported" || scene === "dialog" || scene === "dialog-invalid") {
				throw new DureBackendRequestError(
					"provider_catalog_version_unsupported",
					"older grok",
					{ kind: "operation", disposition: "terminal" },
				);
			}
			if (scene === "not-signed-in") {
				throw new DureBackendRequestError(
					"provider_catalog_not_signed_in",
					"sign in required",
					{ kind: "operation", disposition: "terminal" },
				);
			}
			return {
				models: scene === "models-many" ? GROK_MODELS_MANY : GROK_MODELS_FEW,
			};
		},
	};
}

const catalogSource = catalogSourceForScene();
const noop = () => {};

function Fixture() {
	const [selection, setSelection] = useState<{
		model: string | null;
		effort: string | null;
		permissionMode: "default" | "auto_edit" | "skip_permissions";
	}>({
		model: scene === "models-many" ? "grok-4.5" : null,
		effort: scene === "models-many" ? "medium" : null,
		permissionMode: "default",
	});
	const [dialogOpen, setDialogOpen] = useState(
		scene === "dialog" || scene === "dialog-invalid",
	);

	const launch: AgentRuntimeLaunchSelectionView = {
		ownerKey: "fixture-grok",
		paneId: "agent:fixture-grok",
		loaded: true,
		hydrationError: false,
		model: selection.model,
		effort: selection.effort,
		permissionMode: selection.permissionMode,
		switching: false,
		error: null,
		retryHydration: noop,
		dismissError: noop,
		switchSelection: async (update) => {
			const next = update(selection);
			setSelection({
				model: next.model,
				effort: next.effort,
				permissionMode: next.permissionMode ?? selection.permissionMode,
			});
			return { outcome: "applied" };
		},
	};

	const surface = useAgentLaunchSelectionOwner({
		provider: "grok",
		runtime: "terminal",
		launch,
		catalogSource,
		busy: false,
	});

	useEffect(() => {
		if (scene === "dialog-invalid") {
			const timer = window.setTimeout(() => {
				const save = Array.from(document.querySelectorAll("button")).find(
					(button) => button.textContent?.trim() === t("common.save"),
				);
				save?.click();
			}, 250);
			return () => window.clearTimeout(timer);
		}
		if (scene === "dialog") return;
		const timer = window.setTimeout(() => {
			const trigger = document.querySelector<HTMLElement>(
				`[role="combobox"][aria-label^="${t("agents.chat.modelLabel")}"]`,
			);
			trigger?.focus();
			trigger?.dispatchEvent(
				new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }),
			);
		}, 250);
		return () => window.clearTimeout(timer);
	}, []);

	return (
		<TooltipProvider>
			<div className="flex h-full w-full flex-col items-center justify-start bg-background p-6 text-foreground">
				<div className="flex w-full max-w-2xl items-center justify-between rounded-lg border border-border bg-card px-4 py-2.5 shadow-sm">
					<span className="text-xs font-medium text-muted-foreground">
						Grok Build
					</span>
					{surface && (
						<AgentLaunchSelectionSurfaceControls
							surface={surface}
							busy={false}
						/>
					)}
				</div>
				{(scene === "dialog" || scene === "dialog-invalid") && (
					<CustomModelDialog
						open={dialogOpen}
						providerLabel="Grok Build"
						value={scene === "dialog-invalid" ? "bad model!" : "grok-4.5"}
						onOpenChange={setDialogOpen}
						onSave={(model) => setSelection((current) => ({ ...current, model }))}
					/>
				)}
			</div>
		</TooltipProvider>
	);
}

createRoot(document.getElementById("root") as HTMLElement).render(<Fixture />);

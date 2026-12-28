import {
	chatRuntimeNoteText,
	exactRuntimeVersion,
	modelRuntimeShortfall,
	modelRuntimeShortfallText,
} from "@/lib/agents/providerModelRequirements";
import { t } from "@/lib/i18n";
import { dureBackendRefused } from "@/lib/ipc/dureBackend";
import { PROVIDERS, type Provider } from "@/types";

/** Why `provider_catalog.read` failed, distinguishing backend-named refusals
 * from generic read failures so menus can explain the next step. */
export const PROVIDER_CATALOG_FAILURE_REASONS = [
	"version_unsupported",
	"not_signed_in",
	"failed",
] as const;

export type ProviderCatalogFailureReason =
	(typeof PROVIDER_CATALOG_FAILURE_REASONS)[number];

export function providerCatalogFailureReason(
	error: unknown,
): ProviderCatalogFailureReason {
	if (dureBackendRefused(error, "provider_catalog_version_unsupported")) {
		return "version_unsupported";
	}
	if (dureBackendRefused(error, "provider_catalog_not_signed_in")) {
		return "not_signed_in";
	}
	return "failed";
}

export function providerCatalogFailureText(
	reason: ProviderCatalogFailureReason,
	provider?: Provider,
): string {
	switch (reason) {
		case "version_unsupported":
			return t("agents.catalog.versionUnsupported", {
				provider: provider ? PROVIDERS[provider].label : t("common.provider"),
			});
		case "not_signed_in":
			return t("agents.catalog.notSignedIn");
		case "failed":
			return t("agents.catalog.loadFailed");
	}
}

/** One status line for a model/effort menu from catalog loading and failure state. */
export function providerCatalogStatusText({
	provider,
	loading = false,
	error = false,
	failure,
}: {
	provider?: Provider;
	loading?: boolean;
	error?: boolean;
	failure?: ProviderCatalogFailureReason;
}): string | undefined {
	if (loading) return t("common.loading");
	if (failure !== undefined) return providerCatalogFailureText(failure, provider);
	if (error) return t("agents.catalog.loadFailed");
	return undefined;
}

/** An older installed program that can't list models still lets a person type
 * a model name when the provider takes a `--model` flag. */
export function catalogAllowsCustomModel(
	provider: Provider,
	failure?: ProviderCatalogFailureReason,
): boolean {
	return (
		failure === "version_unsupported" &&
		Boolean(PROVIDERS[provider].modelFlag)
	);
}

/** Whether a missing-login catalog refusal can offer an in-menu sign-in action
 * matching Settings → Agents (local CLI sign-in on this computer, or backend
 * sign-in on a remote host). */
export function catalogAllowsSignIn(
	provider: Provider,
	failure?: ProviderCatalogFailureReason,
	remote = false,
): boolean {
	if (failure !== "not_signed_in") return false;
	return remote
		? Boolean(PROVIDERS[provider].backendSignIn)
		: Boolean(PROVIDERS[provider].loginCmd || PROVIDERS[provider].configEnv);
}

/** One backend's answer to `provider_catalog.read`. */
export interface ObservedProviderCatalogV1 {
	readonly models: readonly ObservedProviderModelV1[];
	/** The provider-program version the backend's Chat runtime runs, when it
	 * pins one apart from the installed CLI that reported `models`. */
	readonly chatRuntimeVersion?: string;
}

export function parseProviderCatalog(
	result: Record<string, unknown>,
): ObservedProviderCatalogV1 | null {
	const models = parseProviderModels(result.models);
	if (!models) return null;
	const chatRuntimeVersion = exactRuntimeVersion(result.chatRuntimeVersion);
	return chatRuntimeVersion === undefined
		? { models }
		: { models, chatRuntimeVersion };
}

export function parseProviderModels(
	models: unknown,
): readonly ObservedProviderModelV1[] | null {
	if (!Array.isArray(models)) return null;
	return models.flatMap((entry): ObservedProviderModelV1[] => {
		if (!entry || typeof entry !== "object") return [];
		const model = entry as Record<string, unknown>;
		if (typeof model.value !== "string" || model.value.length === 0) {
			return [];
		}
		const minimumRuntimeVersion = exactRuntimeVersion(
			model.minimumRuntimeVersion,
		);
		return [
			{
				value: model.value,
				...(typeof model.resolvedModel === "string"
					? { resolvedModel: model.resolvedModel }
					: {}),
				displayName:
					typeof model.displayName === "string" && model.displayName
						? model.displayName
						: model.value,
				...(model.isDefault === true ? { isDefault: true } : {}),
				supportsEffort: model.supportsEffort === true,
				supportedEffortLevels: Array.isArray(model.supportedEffortLevels)
					? model.supportedEffortLevels.filter(
							(level): level is string => typeof level === "string",
						)
					: [],
				...(minimumRuntimeVersion !== undefined
					? { minimumRuntimeVersion }
					: {}),
			},
		];
	});
}

/** One model for a provider's launch `--model` flag. `value` is the exact
 * string the provider CLI accepts (opaque to the core contract); `label` is
 * the display name (product names, not translatable copy). An option with an
 * `unavailableReason` is shown with that reason and can't be chosen. */
interface ProviderModelOption {
	readonly value: string;
	readonly label: string;
	readonly unavailableReason?: string;
}

/** One selectable reasoning effort for a provider's launch config. Same
 * opaque-value contract as models: the CLI owns the meaning. */
export interface ProviderEffortOption {
	readonly value: string;
	readonly label: string;
}

/** Display an unknown model without maintaining a second model registry. */
export function humanizeModelId(value: string): string {
	if (!value.startsWith("claude-")) return value;
	const segments = value
		.slice("claude-".length)
		.split("-")
		.filter((segment) => !/^\d{8}$/.test(segment));
	const words: string[] = [];
	let numeric: string[] = [];
	for (const segment of segments) {
		if (/^\d+$/.test(segment)) {
			numeric.push(segment);
			continue;
		}
		if (numeric.length > 0) {
			words.push(numeric.join("."));
			numeric = [];
		}
		words.push(segment.charAt(0).toUpperCase() + segment.slice(1));
	}
	if (numeric.length > 0) words.push(numeric.join("."));
	return words.length > 0 ? words.join(" ") : value;
}

/** Provider-reported model choices. UI code never supplies a fallback catalog. */
export interface ObservedProviderModelV1 {
	readonly value: string;
	readonly resolvedModel?: string;
	readonly displayName: string;
	/** The model a launch without an explicit model gets. */
	readonly isDefault?: boolean;
	readonly supportsEffort: boolean;
	readonly supportedEffortLevels: readonly string[];
	/** The oldest provider-program version that runs this model, when the
	 * provider has named one. */
	readonly minimumRuntimeVersion?: string;
}

const EFFORT_LABELS: Readonly<Record<string, string>> = {
	low: "Low",
	medium: "Medium",
	high: "High",
	xhigh: "XHigh",
	max: "Max",
	ultra: "Ultra",
};

function effortLabel(value: string): string {
	return EFFORT_LABELS[value] ?? value.charAt(0).toUpperCase() + value.slice(1);
}

/** A model menu: its options and, when one can't be chosen, the footer that
 * names the runtime it is waiting on. */
interface ProviderModelMenu {
	readonly options: readonly ProviderModelOption[];
	readonly runtimeNote?: string;
}

/** The model menu for the catalog. With the version of the program that will
 * run the launch, each model that program is too old for says what it needs,
 * and the menu says what that program is. */
export function catalogModelMenu(
	provider: Provider,
	models: readonly ObservedProviderModelV1[],
	runtimeVersion?: string,
): ProviderModelMenu {
	const options = models.map((model): ProviderModelOption => {
		const needed = modelRuntimeShortfall(model, runtimeVersion);
		return {
			value: model.value,
			label: model.displayName,
			...(needed !== undefined
				? { unavailableReason: modelRuntimeShortfallText(provider, needed) }
				: {}),
		};
	});
	return runtimeVersion !== undefined &&
		options.some((option) => option.unavailableReason !== undefined)
		? { options, runtimeNote: chatRuntimeNoteText(provider, runtimeVersion) }
		: { options };
}

/** Session-mode entries that ride a provider's settings channel rather than
 * its effort flag, so the runtime catalog never lists them. Each is offered
 * whenever the reported ladder includes its gate rung. */
const SESSION_EFFORT_EXTENSIONS: Partial<
	Record<
		Provider,
		readonly { readonly gate: string; readonly option: ProviderEffortOption }[]
	>
> = {
	claude: [
		{ gate: "xhigh", option: { value: "ultracode", label: "Ultracode" } },
	],
};

/** Effort choices from the observed catalog for the selected (or reported)
 * model — matching either the alias value or the canonical id it resolves
 * to. Auto offers the provider default model's efforts; without a reported
 * default, only efforts common to every entry are selectable. An unknown
 * explicit model supplies no effort claims. */
export function catalogEffortOptions(
	provider: Provider,
	models: readonly ObservedProviderModelV1[],
	model: string | null,
): readonly ProviderEffortOption[] {
	const entry =
		model === null
			? models.find((candidate) => candidate.isDefault)
			: models.find(
					(candidate) =>
						candidate.value === model || candidate.resolvedModel === model,
				);
	const levels =
		entry !== undefined
			? entry.supportsEffort
				? entry.supportedEffortLevels
				: []
			: model === null
				? (models[0]?.supportedEffortLevels ?? []).filter((level) =>
						models.every(
							(candidate) =>
								candidate.supportsEffort &&
								candidate.supportedEffortLevels.includes(level),
						),
					)
				: [];
	const options = levels.map((value) => ({ value, label: effortLabel(value) }));
	for (const extension of SESSION_EFFORT_EXTENSIONS[provider] ?? []) {
		if (levels.includes(extension.gate)) options.push(extension.option);
	}
	return options;
}

/** Providers whose model picks include aliases or context-window qualifiers
 * (`[1m]`) that resolve to canonical or dated model ids in transcripts. */
const MODEL_ALIAS_RULES: Partial<
	Record<
		Provider,
		{
			readonly canonicalPrefix: string;
			readonly families: ReadonlySet<string>;
		}
	>
> = {
	claude: {
		canonicalPrefix: "claude-",
		families: new Set(["fable", "haiku", "opus", "sonnet"]),
	},
};

function stripModelWindowSuffix(model: string): string {
	return model.split("[", 1)[0];
}

function isDatedModelRelease(
	canonicalPrefix: string,
	canonical: string,
	candidate: string,
): boolean {
	if (
		!canonical.startsWith(canonicalPrefix) ||
		!candidate.startsWith(`${canonical}-`)
	) {
		return false;
	}
	return /^\d{8}$/u.test(candidate.slice(canonical.length + 1));
}

/** Effort level a provider runs and records in its transcript for `effort`.
 * Differs only for session-mode extensions such as Claude's `ultracode`, which
 * runs at its gate rung (`xhigh`). */
export function observedEffortLevel(
	provider: Provider | string,
	effort: string,
): string {
	const extensions = SESSION_EFFORT_EXTENSIONS[provider as Provider];
	const extension = extensions?.find((entry) => entry.option.value === effort);
	return extension ? extension.gate : effort;
}

/** Whether a turn's recorded effort confirms the selected effort. */
export function sameObservedTurnEffort(
	provider: Provider | string,
	selected: string | null,
	observed: string | null,
): boolean {
	if (selected === observed) return true;
	if (selected === null || observed === null) return false;
	return (
		observedEffortLevel(provider, selected) ===
		observedEffortLevel(provider, observed)
	);
}

/** Whether a turn's recorded model confirms the selected model, resolving
 * provider aliases (such as Claude's `opus` / `opus[1m]` against
 * `claude-opus-5-6` and dated releases) via the session catalog when present. */
export function sameObservedTurnModel(
	provider: Provider | string,
	selected: string | null,
	observed: string | null,
	models?: readonly ObservedProviderModelV1[],
): boolean {
	if (selected === observed) return true;
	if (selected === null || observed === null) return false;
	const rules = MODEL_ALIAS_RULES[provider as Provider];
	const selHasSuffix = rules !== undefined && selected.includes("[");
	const obsHasSuffix = rules !== undefined && observed.includes("[");
	if (selHasSuffix && obsHasSuffix) return false;
	if (selHasSuffix && !observed.startsWith(rules.canonicalPrefix)) return false;
	if (obsHasSuffix && !selected.startsWith(rules.canonicalPrefix)) return false;
	const sel = rules ? stripModelWindowSuffix(selected) : selected;
	const obs = rules ? stripModelWindowSuffix(observed) : observed;
	if (sel === obs) return true;
	const matchCanonical = (canonical: string, target: string) =>
		target === canonical ||
		(rules !== undefined &&
			isDatedModelRelease(rules.canonicalPrefix, canonical, target));
	const selectedEntry = models?.find(
		(entry) =>
			entry.value === selected ||
			(rules !== undefined && stripModelWindowSuffix(entry.value) === sel),
	);
	if (selectedEntry?.resolvedModel) {
		const canonical = rules
			? stripModelWindowSuffix(selectedEntry.resolvedModel)
			: selectedEntry.resolvedModel;
		return matchCanonical(canonical, obs);
	}
	const observedEntry = models?.find(
		(entry) =>
			entry.value === observed ||
			(rules !== undefined && stripModelWindowSuffix(entry.value) === obs),
	);
	if (observedEntry?.resolvedModel) {
		const canonical = rules
			? stripModelWindowSuffix(observedEntry.resolvedModel)
			: observedEntry.resolvedModel;
		return matchCanonical(canonical, sel);
	}
	if (!rules) return false;
	if (rules.families.has(sel)) {
		return obs.startsWith(rules.canonicalPrefix) && obs.split("-").includes(sel);
	}
	if (rules.families.has(obs)) {
		return sel.startsWith(rules.canonicalPrefix) && sel.split("-").includes(obs);
	}
	return (
		isDatedModelRelease(rules.canonicalPrefix, sel, obs) ||
		isDatedModelRelease(rules.canonicalPrefix, obs, sel)
	);
}

import offeredByProvider from "@/contracts/generated/providerLaunchFeatures.json";
import type { ProviderLaunchDefaultsDocumentV1 } from "@/lib/settings/providerLaunchDefaultsContract";
import type { Provider } from "@/types";

/** The launch features each provider offers, generated from the reviewed
 * adapter table (`export_frontend_projections`), never a second list. */
const OFFERED: Readonly<Record<string, readonly string[]>> =
	offeredByProvider;

/** Claude Code's experimental Code Mode, the feature the New agent dialog
 * speaks of. */
export const CODE_MODE_FEATURE = "experimental_code_mode";

/** Every launch feature any provider offers, by name. */
export function providerLaunchFeatureNames(): string[] {
	return [...new Set(Object.values(OFFERED).flat())];
}

/** Whether `provider`'s adapter offers the launch feature `feature`. */
export function providerOffersLaunchFeature(
	provider: Provider,
	feature: string,
): boolean {
	return (OFFERED[provider] ?? []).includes(feature);
}

interface OfferedLaunchFeature {
	provider: Provider;
	/** The feature's name, which also keys its settings copy. */
	feature: string;
}

/** One entry per launch feature the given providers offer, by default every
 * provider that offers any. */
export function offeredLaunchFeatures(
	providers: readonly Provider[] = Object.keys(OFFERED) as Provider[],
): OfferedLaunchFeature[] {
	return providers.flatMap((provider) =>
		(OFFERED[provider] ?? []).map((feature) => ({ provider, feature })),
	);
}

/** The launch features this computer's launch defaults turn on for
 * `provider` and its adapter offers, in name order. None before the local
 * backend's defaults are read. */
export function providerLaunchFeaturesTurnedOn(
	provider: Provider,
	state: {
		providerLaunchDefaults?: ProviderLaunchDefaultsDocumentV1 | null;
		providerLaunchDefaultsProfileId?: string | null;
	},
): string[] {
	if (state.providerLaunchDefaultsProfileId !== "local") return [];
	const offered = OFFERED[provider] ?? [];
	return (state.providerLaunchDefaults?.defaults[provider]?.features ?? [])
		.filter((feature) => offered.includes(feature))
		.sort();
}

const FEATURE_NAME = /^[a-z][a-z0-9_]{0,63}$/;

/** A stored list of launch feature names, or undefined when it isn't one. */
export function parseLaunchFeatureNames(value: unknown): string[] | undefined {
	if (
		!Array.isArray(value) ||
		value.length > 32 ||
		!value.every(
			(name) => typeof name === "string" && FEATURE_NAME.test(name),
		) ||
		new Set(value).size !== value.length
	) {
		return undefined;
	}
	return [...value];
}

/** An SSH Agent's registration fields for the launch features it keeps;
 * nothing for other Agents or when none are on. */
export function sshAgentLaunchFeatures(
	project: { kind: string },
	provider: Provider,
	state: Parameters<typeof providerLaunchFeaturesTurnedOn>[1],
): { launchFeatures?: readonly string[] } {
	if (project.kind !== "ssh") return {};
	const launchFeatures = providerLaunchFeaturesTurnedOn(provider, state);
	return launchFeatures.length > 0 ? { launchFeatures } : {};
}

interface ProviderLaunchFeatureRow extends OfferedLaunchFeature {
	enabled: boolean;
}

/** One row per launch feature the given providers offer, and whether the
 * backend's launch defaults turn it on. */
export function providerLaunchFeatureRows(
	providers: readonly Provider[],
	document: ProviderLaunchDefaultsDocumentV1 | null,
): ProviderLaunchFeatureRow[] {
	return offeredLaunchFeatures(providers).map(({ provider, feature }) => ({
		provider,
		feature,
		enabled: document?.defaults[provider]?.features?.includes(feature) ?? false,
	}));
}

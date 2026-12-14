import offeredLaunchFeatures from "@/contracts/generated/providerLaunchFeatures.json";
import type { ProviderLaunchDefaultsDocumentV1 } from "@/lib/settings/providerLaunchDefaultsContract";
import type { Provider } from "@/types";

/** The launch features each provider offers, generated from the reviewed
 * adapter table (`export_frontend_projections`), never a second list. */
const OFFERED: Readonly<Record<string, readonly string[]>> =
	offeredLaunchFeatures;

/** Every launch feature any provider offers, by name. */
export function providerLaunchFeatureNames(): string[] {
	return [...new Set(Object.values(OFFERED).flat())];
}

interface ProviderLaunchFeatureRow {
	provider: Provider;
	/** The feature's name, which also keys its settings copy. */
	feature: string;
	enabled: boolean;
}

/** One row per launch feature the given providers offer, and whether the
 * backend's launch defaults turn it on. */
export function providerLaunchFeatureRows(
	providers: readonly Provider[],
	document: ProviderLaunchDefaultsDocumentV1 | null,
): ProviderLaunchFeatureRow[] {
	return providers.flatMap((provider) =>
		(OFFERED[provider] ?? []).map((feature) => ({
			provider,
			feature,
			enabled:
				document?.defaults[provider]?.features?.includes(feature) ?? false,
		})),
	);
}

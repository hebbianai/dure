import { useMemo } from "react";
import { useAvailableProviders } from "@/lib/agents/agentInstalls";
import { offeredLaunchFeatures } from "@/lib/settings/providerLaunchFeatures";
import { useStore } from "@/store";

/** The launch features this app offers the person, such as Claude Code's
 * Code Mode: each available provider's, once this computer's backend stores
 * launch features (version 2). Settings → General, each backend's row in
 * Settings → Backends and New agent show a launch feature only while it is
 * here, so none of them offers one the others hide (#2263). */
export function useOfferedLaunchFeatures() {
	const providers = useAvailableProviders();
	const stored = useStore(
		(state) => state.providerLaunchDefaultsReaderVersion === 2,
	);
	return useMemo(
		() => (stored ? offeredLaunchFeatures(providers) : []),
		[stored, providers],
	);
}

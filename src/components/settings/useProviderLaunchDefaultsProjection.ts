import { useStore } from "@/store";
import type { Provider } from "@/types";
import { useEffect } from "react";
import { installProviderLaunchDefaultsProjection } from "@/lib/settings/providerLaunchDefaults";

export function useProviderLaunchDefaultsProjection() {
	useEffect(() => installProviderLaunchDefaultsProjection(), []);
}

/** Only show defaults from the computer that will start the agent. */
export function useInheritedBypass(provider: string | undefined, profileId: string | undefined) {
	return useStore((state) => Boolean(
		provider && state.providerLaunchDefaultsProfileId === profileId &&
		state.skipPermissions[provider as Provider],
	));
}

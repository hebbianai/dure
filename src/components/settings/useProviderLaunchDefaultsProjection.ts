import { useBackendLaunchDefaults } from "@/lib/settings/backendLaunchFeatures";
import { useStore } from "@/store";
import type { Provider } from "@/types";
import { useEffect } from "react";
import { installProviderLaunchDefaultsProjection } from "@/lib/settings/providerLaunchDefaults";

export function useProviderLaunchDefaultsProjection() {
	useEffect(() => installProviderLaunchDefaultsProjection(), []);
}

/** Only show defaults from the computer that will start the agent. */
export function useLaunchPermissions(profileId = "local", provider?: string) {
	const remote = useBackendLaunchDefaults(profileId === "local" ? undefined : profileId);
	const savedProfile = useStore((state) => state.providerLaunchDefaultsProfileId);
	const local = savedProfile === profileId || (savedProfile === null && profileId === "local");
	const backend = useStore((state) => state.providerLaunchDefaultsBackend);
	const failed = useStore((state) => state.providerLaunchDefaultsError);
	const bypass = useStore((state) => provider && state.skipPermissions[provider as Provider]);
	const defaults = remote?.projection;
	const answer = local ? (failed ? undefined : backend)
		: remote?.reading || remote?.failed ? undefined : defaults?.backend;
	return {
		supported: answer ? answer.commandApproval === true : undefined,
		inheritsBypass: Boolean(local ? bypass :
			provider && defaults?.document.defaults[provider]?.permissionMode === "bypass_approvals"),
	};
}

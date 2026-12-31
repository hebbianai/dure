import { useEffect, useState } from "react";
import { type DureBackendProfileSummary, listDureBackendProfiles } from "@/lib/ipc/dureBackendProfiles";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";

/** Settings and Work offer saving only where the local app can write it. */
export function useResumeOptions(profileId: string | undefined) {
	// Only the main window watches profiles. A detached window reads the
	// catalog on demand, while showing a resume question or its setting.
	const catalog = useBackendCompatibilityStore(({ profiles }) => profileId ? profiles : undefined);
	const lookup = catalog?.length === 0 ? profileId : undefined;
	const [found, setFound] = useState<DureBackendProfileSummary>();
	useEffect(() => {
		if (!lookup) { setFound(undefined); return; }
		let current = true;
		void listDureBackendProfiles().catch(() => []).then((profiles) => {
			if (current) setFound(profiles.find(({ id }) => id === lookup));
		});
		return () => { current = false; };
	}, [lookup]);
	const profile = lookup && found?.id === lookup ? found : catalog?.find(({ id }) => id === profileId);
	if (!profile?.offersResumeChoice) return "summary";
	return profileId === LOCAL_BACKEND_PROFILE && profile.remembersResumeChoice ? "remember" : "both";
}

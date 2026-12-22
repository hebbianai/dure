import { invoke } from "@tauri-apps/api/core";
import { Update } from "@tauri-apps/plugin-updater";
import type { UiPrefs } from "@/lib/settings/uiPrefs";

/** Whether this app takes every version from the Beta feed rather than only
 * those promoted to Stable (#2865). Unset is Beta: until the first Stable
 * version exists, everyone who has the app is on Beta. */
export function getsBetaVersions(
	prefs: Pick<UiPrefs, "appUpdateBeta">,
): boolean {
	return prefs.appUpdateBeta !== false;
}

/** The release on the chosen feed that is newer than this app, or null. The
 * Tauri adapter owns both feed URLs; downloading, the signature check and
 * installing stay the updater plugin's own, on the resource it returns. */
export async function checkAppUpdateFeed(beta: boolean): Promise<Update | null> {
	const offer = await invoke<ConstructorParameters<typeof Update>[0] | null>(
		"app_update_check",
		{ beta },
	);
	return offer ? new Update(offer) : null;
}

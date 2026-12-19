import { resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import {
	createDureBrowserClient,
	isBrowserPlatformUnavailable,
} from "@/lib/ipc/dureBrowser";

/** Whether the computer of the backend `profileId` names can run the Browser:
 *  that backend's own answer, the one `dure browser runtime status` gives. A
 *  backend that gives none counts as able: its Browser pane says what is
 *  wrong. */
export async function canRunBrowserOn(profileId: string): Promise<boolean> {
	try {
		const authority =
			await resolveSelectedDureBackendRouteAuthority(profileId);
		await createDureBrowserClient(authority).runtimeInstallation();
		return true;
	} catch (error) {
		return !isBrowserPlatformUnavailable(error);
	}
}

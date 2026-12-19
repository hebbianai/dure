import { resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import {
	createDureBrowserClient,
	isBrowserPlatformUnavailable,
} from "@/lib/ipc/dureBrowser";

/** Refuses where the computer of `client`'s backend can't run the Browser:
 *  that backend's own answer, the one `dure browser runtime status` gives.
 *  Anything else that is wrong there is for the pane's next step to say. */
export async function requireBrowserPlatform(
	client: Pick<
		ReturnType<typeof createDureBrowserClient>,
		"runtimeInstallation"
	>,
): Promise<void> {
	try {
		await client.runtimeInstallation();
	} catch (error) {
		if (isBrowserPlatformUnavailable(error)) throw error;
	}
}

/** Whether the computer of the backend `profileId` names can run the Browser.
 *  A backend that gives no answer counts as able: its Browser pane says what
 *  is wrong. */
export async function canRunBrowserOn(profileId: string): Promise<boolean> {
	try {
		await requireBrowserPlatform(
			createDureBrowserClient(
				await resolveSelectedDureBackendRouteAuthority(profileId),
			),
		);
		return true;
	} catch (error) {
		return !isBrowserPlatformUnavailable(error);
	}
}

// Whether this app asks the person about a start's folder (#3460), so that what
// says a start waits doesn't send them to another computer, or does.
import { SIGNED_FOLDER_ANSWERS } from "@/lib/ipc/dureFolderQuestions";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";

/** For a start on `profileId`: here, or on a server that takes this app's
 * answers. A question on an older server is answered in Dure there. */
export function folderAnswersHere(
	profileId: string | undefined,
	{ profiles } = useBackendCompatibilityStore.getState(),
): boolean {
	return (
		profileId === "local" ||
		profiles.some(
			({ id, missingCapabilities }) =>
				id === profileId && !missingCapabilities.includes(SIGNED_FOLDER_ANSWERS),
		)
	);
}

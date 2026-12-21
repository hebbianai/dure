import {
	normalizeSpacesViewOptions,
	type SpacesViewOptions,
} from "@/lib/spaces/spacesViewOptions";

const STORAGE_KEY = "dure.homeView.v1";

/** The person's saved view. Until they choose a grouping, home opens by
 * project, as the desktop's Work list does. */
export function loadHomeViewOptions(
	storage: Pick<Storage, "getItem"> = localStorage,
): SpacesViewOptions {
	try {
		return normalizeSpacesViewOptions(
			JSON.parse(storage.getItem(STORAGE_KEY) ?? "null"),
		);
	} catch {
		return normalizeSpacesViewOptions(undefined);
	}
}

export function saveHomeViewOptions(
	value: SpacesViewOptions,
	storage: Pick<Storage, "setItem"> = localStorage,
): void {
	try {
		storage.setItem(STORAGE_KEY, JSON.stringify(value));
	} catch {
		// The current view still works when persistent storage is unavailable.
	}
}

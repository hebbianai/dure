import { rehydrateAppStoreFromDurableStorage } from "@/store";

/** The quick message box's window keeps no settings and follows no other
 * window: each time it is shown it reads again what the app saved, so a
 * look or language the person picked since shows. It writes none back. */
export function readSavedSettings(): Promise<void> {
	return rehydrateAppStoreFromDurableStorage();
}

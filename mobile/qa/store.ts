import { readAppStore } from "../src/appStore";

/** `&store=<version>` has the phone's last App Store read list that version
 *  (`&store=none`: the store listed nothing), as if read just now; without
 *  it the page keeps whatever this browser read before. The read is the
 *  app's own (`readAppStore`) with a canned answer, so nothing leaves the
 *  page. */
export async function applyQaStore(query: URLSearchParams): Promise<void> {
	const version = query.get("store");
	if (version === null) return;
	await readAppStore({
		fetch: async () => Response.json({ results: version === "none" ? [] : [{ version }] }),
		// Seen as never read, so the read is always due; written where the screens read it.
		storage: { getItem: () => null, setItem: (key, value) => localStorage.setItem(key, value) },
	});
}

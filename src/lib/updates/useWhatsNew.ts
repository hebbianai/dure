import { useEffect, useState } from "react";
import { type WhatsNewEntry, whatsNewSince } from "@/lib/updates/whatsNew";
import { useStore } from "@/store";

/** The list this build carries; empty when it was built without one. It is
 * read when somebody is about to see it, never while the app starts. */
async function loadWhatsNew(): Promise<readonly WhatsNewEntry[]> {
	try {
		return (await import("@/lib/updates/whatsNewEntries")).whatsNewEntries;
	} catch (error) {
		console.warn("[whats-new] the list could not be read", error);
		return [];
	}
}

/** The build's list, read once somebody is about to see it. Undefined until then. */
function useWhatsNewEntries(wanted: boolean): readonly WhatsNewEntry[] | undefined {
	const [entries, setEntries] = useState<readonly WhatsNewEntry[]>();
	const load = wanted && entries === undefined;
	useEffect(() => {
		if (!load) return;
		let disposed = false;
		void loadWhatsNew().then((loaded) => {
			if (!disposed) setEntries(loaded);
		});
		return () => {
			disposed = true;
		};
	}, [load]);
	return entries;
}

/** What changed for this person in the `installed` version, and since which
 * one. It stays the same list until the next update. */
export function useWhatsNew(installed: string | null | undefined, wanted: boolean) {
	const entries = useWhatsNewEntries(wanted);
	const since = useStore((s) => {
		const record = s.uiPrefs.appUpdateReminder;
		return record?.version === installed ? record?.since : undefined;
	});
	if (!installed || !entries) return;
	return { since, entries: whatsNewSince(entries, installed, since), listed: entries.length > 0 };
}

import { compareVersions, extractVersion, isNewerVersion } from "@/lib/updates/version";

/** Where a person meets a change, in the order the list shows. */
const WHATS_NEW_AREAS = ["work", "phone", "spaces", "settings", "commandLine", "elsewhere"] as const;
export type WhatsNewArea = (typeof WHATS_NEW_AREAS)[number];

/** One change as one sentence, as `scripts/lib/whats-new.mjs` collects it. */
export interface WhatsNewEntry {
	version: string;
	pr: number;
	area: WhatsNewArea;
	text: string;
}

/** What changed from the version a person had, `since`, up to the `installed`
 * one. Without a version before, only what the installed one brought. */
export function whatsNewSince(
	entries: readonly WhatsNewEntry[],
	installed: string,
	since?: string,
): WhatsNewEntry[] {
	const running = extractVersion(installed);
	if (!running) return [];
	return entries.filter(({ version }) => {
		const changed = extractVersion(version);
		if (!changed) return false;
		const order = compareVersions(changed, running);
		return since === undefined ? order === 0 : order <= 0 && isNewerVersion(version, since);
	});
}

/** The areas that have entries, each newest first as the build lists them. */
export function whatsNewByArea(entries: readonly WhatsNewEntry[]) {
	return WHATS_NEW_AREAS.map((area) => ({ area, entries: entries.filter((entry) => entry.area === area) }))
		.filter((group) => group.entries.length > 0);
}

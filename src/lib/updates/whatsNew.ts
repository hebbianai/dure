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

/** The list as an update feed carries it, which is not signed: only entries
 * this app can show, each as one plain line. Undefined without a list. */
export function readWhatsNewEntries(value: unknown): WhatsNewEntry[] | undefined {
	if (!Array.isArray(value)) return;
	return value.flatMap((item: Partial<Record<keyof WhatsNewEntry, unknown>> | null): WhatsNewEntry[] => {
		const { version, pr, area, text } = item ?? {};
		const words = typeof text === "string" ? text.replace(/[\p{Cc}\p{Cf}\s]+/gu, " ").trim().slice(0, 300).replace(/\p{Cs}/gu, "") : "";
		if (typeof version !== "string" || !Number.isSafeInteger(pr) || Number(pr) < 1 || !words) return [];
		// A newer release may name an area that this version doesn't know yet.
		return [{ version, pr: Number(pr), area: WHATS_NEW_AREAS.find((known) => known === area) ?? "elsewhere", text: words }];
	});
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

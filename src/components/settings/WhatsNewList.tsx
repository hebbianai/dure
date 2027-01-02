import { WhatsNewEntries } from "@/components/common/WhatsNewEntries";
import { useWhatsNew } from "@/lib/updates/useWhatsNew";

/** What changed for this person since the version they had before. The line
 * after an update and Settings show the same list. Nothing in a build without one. */
export function WhatsNewList({ version }: { version: string }) {
	const whatsNew = useWhatsNew(version, true);
	return whatsNew?.listed ? <WhatsNewEntries version={version} {...whatsNew} /> : null;
}

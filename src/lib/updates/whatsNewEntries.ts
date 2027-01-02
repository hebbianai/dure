import type { WhatsNewEntry } from "@/lib/updates/whatsNew";

/** What changed in the versions up to this one, newest first. Empty here: the
 * app's build fills it from git (`scripts/lib/whats-new.mjs`). A checkout, a
 * test and a build without the history have no list. Load it lazily. */
export const whatsNewEntries: readonly WhatsNewEntry[] = [];

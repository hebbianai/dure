// The envelope a personal workspace's host answers in: what was asked for, or
// why not. The desktop gets it from its backend, the phone from a computer.
import { readHostRefusal, type TeamRefused } from "@/lib/team/client/contract";
import { type HostDocument, record } from "@/lib/team/client/wireReaders";

/** What `read` makes of the document, or its refusal. */
export function readHostDocument<T>(
	answered: unknown,
	read: (document: HostDocument) => T | TeamRefused,
): T | TeamRefused {
	const doc = record(answered);
	if (!doc) return { refused: { reason: "unreadable" } };
	if (doc.refused !== undefined) return readHostRefusal(doc.refused);
	// This backend did not send it on, as the home of its agents.
	if (typeof doc.refusedAtHome === "string") return { refused: { reason: `home.${doc.refusedAtHome}` } };
	return read(doc);
}

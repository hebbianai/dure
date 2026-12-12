export const MAX_DISCOVERED_SESSIONS = 600;

/** Where a conversation was listed from. */
interface ConversationSource {
	readonly executionLocation: "local" | "ssh";
	readonly hostId?: string;
}

/** What tells one listed conversation from another, and orders them. */
interface ListedConversation extends ConversationSource {
	readonly provider: string;
	readonly id: string;
	readonly mtime: number;
}

/** Names one place conversations are listed from: this computer or one saved
 * SSH host. */
export function providerConversationSourceKey(
	source: ConversationSource,
): string {
	return source.executionLocation === "ssh"
		? `ssh:${source.hostId ?? "unknown"}`
		: "local";
}

/** Each conversation of each source once, newest first, up to the bound. */
export function newestProviderConversations<T extends ListedConversation>(
	records: readonly T[],
): T[] {
	const seen = new Set<string>();
	return records
		.filter((record) => {
			const identity = `${providerConversationSourceKey(record)}\0${record.provider}\0${record.id}`;
			if (seen.has(identity)) return false;
			seen.add(identity);
			return true;
		})
		.sort(
			(left, right) =>
				right.mtime - left.mtime ||
				left.provider.localeCompare(right.provider) ||
				left.id.localeCompare(right.id),
		)
		.slice(0, MAX_DISCOVERED_SESSIONS);
}

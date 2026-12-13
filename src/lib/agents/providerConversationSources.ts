// Where past provider conversations are listed from, and how their lists
// become one. Reading them is providerConversationDiscovery.ts.
import { sshHostSecretId } from "@/lib/ssh/sshCredentialClaim";
import type { SshHostConfig } from "@/types";

const MAX_AUTOMATIC_REMOTE_HOSTS = 8;
export const MAX_DISCOVERED_SESSIONS = 600;

/** Where a conversation was listed from. */
export interface ConversationSource {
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

function canScanWithoutInteraction(host: SshHostConfig): boolean {
	if (host.auth === "password") return Boolean(sshHostSecretId(host));
	if (host.auth === "key") return Boolean(host.keyPath?.trim());
	return host.auth === "auto";
}

/** The saved hosts conversations are listed from by themselves, by id: those
 * that can be read without asking the person anything. */
export function listedConversationHosts(
	hosts: readonly SshHostConfig[],
): ReadonlyMap<string, SshHostConfig> {
	const listed = new Map<string, SshHostConfig>();
	for (const host of hosts) {
		if (listed.size >= MAX_AUTOMATIC_REMOTE_HOSTS) break;
		const hostId = host.id.trim();
		if (hostId && !listed.has(hostId) && canScanWithoutInteraction(host)) {
			listed.set(hostId, host);
		}
	}
	return listed;
}

/** The key of every source conversations are listed from by themselves. */
export function listedConversationSourceKeys(
	hosts: readonly SshHostConfig[],
): string[] {
	return [
		providerConversationSourceKey({ executionLocation: "local" }),
		...[...listedConversationHosts(hosts).keys()].map((hostId) =>
			providerConversationSourceKey({ executionLocation: "ssh", hostId }),
		),
	];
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

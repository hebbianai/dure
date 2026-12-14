import type { SshKeyAsk, SshKeyAskHost } from "@/lib/ipc";
import { keyQuestion } from "@/lib/ssh/sshHostTrust";
import type { SshHostConfig } from "@/types";

/** The most Hosts the app takes at once: more than a phone is shown asks
 *  for. */
const MAX_HOSTS = 64;

/** The Hosts whose keys wait on the person, as the main window describes
 *  them to the app for the person's own paired phones: one per Host this app
 *  lists, with the Agent that asked on its newest waiting card, newest
 *  first and no more than the app takes. The app builds what a phone shows
 *  about each key from its own files; the label and the Agent are the only
 *  words this window adds. */
export function keyAskHostsForPhones(
	waiting: readonly SshKeyAsk[],
	hosts: readonly SshHostConfig[],
	askerName: (ask: SshKeyAsk) => string | undefined,
): SshKeyAskHost[] {
	const byId = new Map(hosts.map((host) => [host.id, host]));
	const newest = new Map<string, SshKeyAsk>();
	for (const ask of waiting) {
		if (ask.state !== "waiting") continue;
		const kept = newest.get(ask.hostId);
		if (!kept || ask.since > kept.since) newest.set(ask.hostId, ask);
	}
	const newestFirst = [...newest.values()].sort((a, b) =>
		a.since < b.since ? 1 : a.since > b.since ? -1 : 0,
	);
	return newestFirst.flatMap((ask) => {
		const host = byId.get(ask.hostId);
		if (!host) return [];
		const askedBy = askerName(ask);
		return [
			{
				question: keyQuestion(host),
				label: host.name,
				...(askedBy ? { askedBy } : {}),
			},
		];
	}).slice(0, MAX_HOSTS);
}

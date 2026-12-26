import { useMemo } from "react";
import { CornerNotice } from "@/components/common/CornerNotice";
import { SshKeyAskCard } from "@/components/ssh/SshKeyAskCard";
import type { SshKeyAsk } from "@/lib/ipc";
import { useSshKeyAskHosts } from "@/components/ssh/useSshKeyAskState";
import { useSshKeyAsks, waitingKeyAsks, withCardInFront } from "@/lib/ssh/sshKeyAsks";
import { useSshKeyCardInFront } from "@/lib/ssh/sshKeyCardState";

/** The keys waiting for the person, oldest first, of the Hosts this app
 *  lists, while `reading`. */
export function useWaitingSshKeyAsks(reading: boolean): readonly SshKeyAsk[] {
	const asks = useSshKeyAsks(reading);
	const hosts = useSshKeyAskHosts();
	return useMemo(
		() => waitingKeyAsks(asks, new Set(hosts.map((host) => host.id))),
		[asks, hosts],
	);
}

/** The corner's card for the oldest key waiting for the person, one at a
 *  time, or the one the person brought to the front. `hidden` keeps the
 *  corner for a modal or a card that outranks it; the card is mounted again
 *  when it comes back, and holds again. */
export function SshKeyAskCorner({
	waiting,
	hidden,
}: {
	waiting: readonly SshKeyAsk[];
	hidden: boolean;
}) {
	const hosts = useSshKeyAskHosts();
	const first = withCardInFront(waiting, useSshKeyCardInFront())[0];
	const host = first && hosts.find((candidate) => candidate.id === first.hostId);
	if (hidden || !first || !host) return null;
	return (
		<CornerNotice>
			<SshKeyAskCard
				// A new key, or another Host's, is a new card with its own hold.
				key={`${first.hostId}\n${first.fingerprint}`}
				ask={first}
				host={host}
				more={waiting.length - 1}
			/>
		</CornerNotice>
	);
}

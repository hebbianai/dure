// What one backend's card in Settings → Backends says of relays (#1799):
// agents on one remote backend messaging agents on another, through this
// computer, one way. Each relay shows on both backends' cards, each from
// its own side; a new one is offered from the backend whose agents send.
// And which card of a backend that two Hosts reach has its messages on.

import type {
	ClientLinkConsentsV1,
	ClientLinkRelayViewV1,
} from "@/lib/ipc/dureClientLinkConsents";
import { type SshAddress, sameSshAddress } from "@/lib/ssh/sshAddress";

/** One relay as a card shows it: from its backend (`from`) or to it
 * (`to`); whether it passes now; and, when it doesn't, whether it can be
 * turned on again now, which needs messages from both backends on. */
export interface BackendRelayLine {
	readonly relay: ClientLinkRelayViewV1;
	readonly side: "from" | "to";
	readonly passes: boolean;
	readonly canTurnOnAgain: boolean;
}

/** A backend a new relay from this one may go to, and the host the person
 * types for it where the backend asks at a terminal. */
export interface BackendRelayTarget {
	readonly profileId: string;
	readonly host: string;
}

/** What a card needs of a backend: its profile, and where it points when it
 * is reached over SSH. */
interface RelayBackend {
	readonly profileId: string;
	readonly remote: { readonly host: string } | null;
}

function messagesOn(consents: ClientLinkConsentsV1, profileId: string) {
	return (
		consents.keyUsable &&
		consents.consents.some(
			(consent) => consent.profileId === profileId && consent.holds,
		)
	);
}

/** The other profile of `profileId`'s own backend, at the same address, whose
 * messages are on while this one's are off. This computer keeps what it
 * delivers by profile, so one backend read over two would deliver a message
 * twice: its messages are on through one of them at a time. */
export function messagesOnThroughOther(
	profileId: string,
	consents: ClientLinkConsentsV1,
	backends: readonly {
		readonly profileId: string;
		readonly remote: SshAddress | null;
	}[],
): string | undefined {
	if (messagesOn(consents, profileId)) return undefined;
	const own = backends.find((backend) => backend.profileId === profileId);
	return backends.find(
		({ profileId: other, remote }) =>
			other !== profileId &&
			own?.remote &&
			remote &&
			sameSshAddress(own.remote, remote) &&
			messagesOn(consents, other),
	)?.profileId;
}

/** The relays from and to `profileId`'s backend: from it first, then to it,
 * each by the other backend's profile. None where this computer's backend
 * passes no relays. */
export function relayLinesOf(
	profileId: string,
	consents: ClientLinkConsentsV1,
): readonly BackendRelayLine[] {
	const line = (
		relay: ClientLinkRelayViewV1,
		side: BackendRelayLine["side"],
	): BackendRelayLine => {
		const passes = relay.holds && consents.keyUsable;
		return {
			relay,
			side,
			passes,
			canTurnOnAgain:
				!passes &&
				messagesOn(consents, relay.from) &&
				messagesOn(consents, relay.to),
		};
	};
	const relays = consents.relays ?? [];
	const byOther =
		(other: (relay: ClientLinkRelayViewV1) => string) =>
		(left: ClientLinkRelayViewV1, right: ClientLinkRelayViewV1) =>
			other(left).localeCompare(other(right));
	return [
		...relays
			.filter((relay) => relay.from === profileId)
			.sort(byOther((relay) => relay.to))
			.map((relay) => line(relay, "from")),
		...relays
			.filter((relay) => relay.to === profileId)
			.sort(byOther((relay) => relay.from))
			.map((relay) => line(relay, "to")),
	];
}

/** The backends a new relay from `profileId`'s may go to: each other backend
 * reached over SSH whose agents' messages are on here, with no relay from
 * this one yet. None unless this computer's backend passes relays and this
 * backend's messages are on. */
export function relayTargetsOf(
	profileId: string,
	consents: ClientLinkConsentsV1,
	backends: readonly RelayBackend[],
): readonly BackendRelayTarget[] {
	const relays = consents.relays;
	if (!relays || !messagesOn(consents, profileId)) return [];
	return backends
		.filter(
			(backend) =>
				backend.profileId !== profileId &&
				messagesOn(consents, backend.profileId) &&
				!relays.some(
					(relay) => relay.from === profileId && relay.to === backend.profileId,
				),
		)
		.flatMap((backend) =>
			backend.remote
				? [{ profileId: backend.profileId, host: backend.remote.host }]
				: [],
		)
		.sort((left, right) => left.profileId.localeCompare(right.profileId));
}

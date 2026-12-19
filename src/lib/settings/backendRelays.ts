// What one backend's card in Settings → Backends says of relays (#1799):
// agents on one remote backend messaging agents on another, through this
// computer, one way. Each relay shows on both backends' cards, each from
// its own side; a new one is offered from the backend whose agents send.
// And which card of a backend that two Hosts reach has its messages on.

import type {
	ClientLinkConsentsV1,
	ClientLinkConsentViewV1,
	ClientLinkRelayViewV1,
} from "@/lib/ipc/dureClientLinkConsents";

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

/** Who has the messages of one backend on, as one of its profiles sees it. */
export interface BackendMessagesOn {
	/** The consents that hold for the backend: the profile's own first. */
	readonly through: readonly ClientLinkConsentViewV1[];
	/** The other profiles of the backend: off on one is off on all. */
	readonly others: readonly string[];
}

/** Who has the messages of `profileId`'s backend on, as this computer's
 * backend says; nobody while they are off. Two can hold: consent given before
 * one backend had one, or before its Hosts were known to be one. */
export function messagesOnFor(
	profileId: string,
	consents: ClientLinkConsentsV1,
): BackendMessagesOn {
	const own = (consent: ClientLinkConsentViewV1) =>
		consent.profileId === profileId;
	const through = consents.consents
		.filter(
			(consent) =>
				messagesOn(consents, consent.profileId) &&
				(own(consent) || consent.alsoFor?.includes(profileId)),
		)
		.sort((left, right) => Number(own(right)) - Number(own(left)));
	const reached = through.flatMap((consent) => [
		consent.profileId,
		...(consent.alsoFor ?? []),
	]);
	return {
		through,
		others: [...new Set(reached)].filter((other) => other !== profileId),
	};
}

/** `profileId` and every other profile of its backend. */
const profilesOf = (profileId: string, consents: ClientLinkConsentsV1) => [
	profileId,
	...messagesOnFor(profileId, consents).others,
];

/** The relays from and to `profileId`'s backend, whichever of its profiles
 * they were given for: from it first, then to it, each by the other backend's
 * profile. None where this computer's backend passes no relays. */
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
	const own = profilesOf(profileId, consents);
	const byOther =
		(other: (relay: ClientLinkRelayViewV1) => string) =>
		(left: ClientLinkRelayViewV1, right: ClientLinkRelayViewV1) =>
			other(left).localeCompare(other(right));
	return [
		...relays
			.filter((relay) => own.includes(relay.from))
			.sort(byOther((relay) => relay.to))
			.map((relay) => line(relay, "from")),
		...relays
			.filter((relay) => own.includes(relay.to))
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
	if (!relays || messagesOnFor(profileId, consents).through.length === 0)
		return [];
	const own = profilesOf(profileId, consents);
	return backends
		.filter((backend) => {
			const there = profilesOf(backend.profileId, consents);
			return (
				!own.includes(backend.profileId) &&
				messagesOn(consents, backend.profileId) &&
				!relays.some(
					(relay) => own.includes(relay.from) && there.includes(relay.to),
				)
			);
		})
		.flatMap((backend) =>
			backend.remote
				? [{ profileId: backend.profileId, host: backend.remote.host }]
				: [],
		)
		.sort((left, right) => left.profileId.localeCompare(right.profileId));
}

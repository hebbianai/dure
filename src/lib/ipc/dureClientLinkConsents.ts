// Consent for a remote backend's agents to message this computer's agents
// (#1799), and for one remote backend's agents to message another's through
// this computer (a relay), as this computer's own backend keeps them
// (`client_link.v1`, `client_link.relay.v1`): the same operations
// `dure profiles messages` uses. The backend alone decides
// how it asks the person: at the system's prompt on macOS, which only the
// person can answer, or with the profile's host typed by the person
// elsewhere. Nothing here asks any other way.

import { t } from "@/lib/i18n";
import {
	createDureBackendRequester,
	type DureBackendInvoke,
	DureBackendRequestError,
	dureBackendCapabilityMissing,
} from "@/lib/ipc/dureBackend";
import { asRecord } from "@/lib/payloadGuards";

export type ClientLinkScope = "introduced" | "any";

/** How this computer's backend asks the person for consent. */
type ClientLinkAsking = "presence" | "terminal";

/** Why a profile's link isn't reading now, in the backend's words. */
type ClientLinkFailure =
	| "unsupported"
	| "refused"
	| "unreachable"
	| "malformed"
	| "stale"
	| "moved"
	| "local";

export interface ClientLinkStateV1 {
	readonly phase: "linking" | "reading" | "retrying" | "parked";
	readonly lastReadAtMs: number | null;
	readonly delivered: number;
	readonly notDelivered: number;
	readonly held: number;
	readonly failuresInARow: number;
	readonly lastFailure: ClientLinkFailure | null;
	/** The server was reached and accepted none of this computer's SSH keys.
	 * `lastFailure` then says `unreachable`, as before there was this field. */
	readonly loginDenied?: true;
}

/** Why a consent no longer holds, as the backend says it. */
type ClientLinkLapse =
	| "moved"
	| "terminal"
	| "unconfirmed"
	/** The backend can't read its record of removed profiles (#2202). */
	| "removals_unreadable";

const LAPSES: ReadonlySet<string> = new Set([
	"moved",
	"terminal",
	"unconfirmed",
	"removals_unreadable",
]);

/** One profile's consent: what it opens up, how and when it was given,
 * whether it holds now, why not when the backend says, and what its link
 * is doing. */
export interface ClientLinkConsentViewV1 {
	readonly profileId: string;
	readonly scope: ClientLinkScope;
	readonly grantedVia: "presence" | "terminal";
	readonly grantedAtMs: number;
	readonly holds: boolean;
	/** Absent from a backend that doesn't say, or for a reason this app
	 * doesn't know. */
	readonly lapsed?: ClientLinkLapse;
	/** The other profiles that reach the same backend, while the consent
	 * holds: its messages are on or off for all of them together. */
	readonly alsoFor?: readonly string[];
	readonly link?: ClientLinkStateV1;
}

/** One relay's consent: agents on `from` may message agents on `to`,
 * through this computer, one way; how and when it was given, and whether it
 * holds now. */
export interface ClientLinkRelayViewV1 {
	readonly from: string;
	readonly to: string;
	readonly grantedVia: "presence" | "terminal";
	readonly grantedAtMs: number;
	readonly holds: boolean;
}

export interface ClientLinkConsentsV1 {
	readonly asks: ClientLinkAsking;
	/** Whether any consent can hold now: not while the backend's key is
	 * retired, missing or unreadable. */
	readonly keyUsable: boolean;
	readonly consents: readonly ClientLinkConsentViewV1[];
	/** Null when this computer's backend passes no relays: it doesn't say it
	 * does, as one before #2253 doesn't, whose relays could never be given. */
	readonly relays: readonly ClientLinkRelayViewV1[] | null;
}

const invalid = () =>
	new DureBackendRequestError(
		"client_link_response_invalid",
		t("settings.backends.messages.failed.invalid"),
		{ kind: "contract" },
	);

/** Whether this computer's backend predates consent: it doesn't declare
 * `client_link.v1`, or doesn't know the operation. */
export function clientLinkConsentsUnsupported(error: unknown): boolean {
	return (
		dureBackendCapabilityMissing(error, "client_link.v1") ||
		(error instanceof DureBackendRequestError &&
			error.code === "backend_operation_unsupported")
	);
}

function requester(invokeCommand?: DureBackendInvoke) {
	return createDureBackendRequester({
		profileId: "local",
		invokeCommand,
		invalidResponseCode: "client_link_response_invalid",
		invalidResponseMessage: "settings.backends.messages.failed.invalid",
		backendChangedCode: "client_link_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "client_link_transport_failed",
		requestFailedMessage: "settings.backends.messages.failed.transport",
	});
}

const FAILURES: ReadonlySet<string> = new Set([
	"unsupported",
	"refused",
	"unreachable",
	"malformed",
	"stale",
	"moved",
	"local",
]);

const count = (value: unknown): number | undefined =>
	Number.isSafeInteger(value) && (value as number) >= 0
		? (value as number)
		: undefined;

function parseLink(value: unknown): ClientLinkStateV1 | undefined {
	const link = asRecord(value);
	const phase = link?.phase;
	const delivered = count(link?.delivered);
	const notDelivered = count(link?.notDelivered);
	const held = count(link?.held);
	const failuresInARow = count(link?.failuresInARow);
	const lastReadAtMs = link?.lastReadAtMs;
	const lastFailure = link?.lastFailure;
	if (
		!link ||
		(phase !== "linking" &&
			phase !== "reading" &&
			phase !== "retrying" &&
			phase !== "parked") ||
		delivered === undefined ||
		notDelivered === undefined ||
		held === undefined ||
		failuresInARow === undefined ||
		(lastReadAtMs !== null && count(lastReadAtMs) === undefined) ||
		(lastFailure !== null &&
			(typeof lastFailure !== "string" || !FAILURES.has(lastFailure)))
	) {
		return undefined;
	}
	return {
		phase,
		lastReadAtMs: lastReadAtMs as number | null,
		delivered,
		notDelivered,
		held,
		failuresInARow,
		lastFailure: lastFailure as ClientLinkFailure | null,
		...(link.loginDenied === true ? { loginDenied: true as const } : {}),
	};
}

function parseConsent(value: unknown): ClientLinkConsentViewV1 | undefined {
	const entry = asRecord(value);
	const consent = asRecord(entry?.consent);
	const scope = consent?.scope;
	const grantedVia = consent?.grantedVia;
	const grantedAtMs = count(consent?.grantedAtMs);
	if (
		!entry ||
		!consent ||
		typeof consent.profileId !== "string" ||
		(scope !== "introduced" && scope !== "any") ||
		(grantedVia !== "presence" && grantedVia !== "terminal") ||
		grantedAtMs === undefined ||
		typeof entry.holds !== "boolean"
	) {
		return undefined;
	}
	const link =
		entry.link === null || entry.link === undefined
			? undefined
			: parseLink(entry.link);
	if (entry.link !== null && entry.link !== undefined && !link)
		return undefined;
	const { alsoFor } = entry;
	if (
		alsoFor !== undefined &&
		!(
			Array.isArray(alsoFor) &&
			alsoFor.every((profileId) => typeof profileId === "string")
		)
	)
		return undefined;
	return {
		profileId: consent.profileId,
		scope,
		grantedVia,
		grantedAtMs,
		holds: entry.holds,
		...(typeof entry.lapsed === "string" && LAPSES.has(entry.lapsed)
			? { lapsed: entry.lapsed as ClientLinkLapse }
			: {}),
		...(alsoFor ? { alsoFor } : {}),
		...(link ? { link } : {}),
	};
}

function parseRelay(value: unknown): ClientLinkRelayViewV1 | undefined {
	const entry = asRecord(value);
	const relay = asRecord(entry?.relay);
	const from = asRecord(relay?.from)?.profileId;
	const to = asRecord(relay?.to)?.profileId;
	const grantedVia = relay?.grantedVia;
	const grantedAtMs = count(relay?.grantedAtMs);
	if (
		typeof from !== "string" ||
		typeof to !== "string" ||
		(grantedVia !== "presence" && grantedVia !== "terminal") ||
		grantedAtMs === undefined ||
		typeof entry?.holds !== "boolean"
	) {
		return undefined;
	}
	return { from, to, grantedVia, grantedAtMs, holds: entry.holds };
}

/** Every consent this computer's backend keeps, and how it asks. */
export async function readClientLinkConsents(
	invokeCommand?: DureBackendInvoke,
): Promise<ClientLinkConsentsV1> {
	const response = await requester(invokeCommand)(
		"client_link.consents",
		{ schemaVersion: 1 },
		{ kind: "complete_selected_snapshot" },
	);
	const result = asRecord(response.result);
	const asks = result?.asks;
	if (
		result?.schemaVersion !== 1 ||
		(asks !== "presence" && asks !== "terminal") ||
		typeof result.keyUsable !== "boolean" ||
		!Array.isArray(result.consents)
	) {
		throw invalid();
	}
	const consents: ClientLinkConsentViewV1[] = [];
	for (const entry of result.consents) {
		const consent = parseConsent(entry);
		if (!consent) throw invalid();
		consents.push(consent);
	}
	let relays: ClientLinkRelayViewV1[] | null = null;
	if (result.passesRelays === true) {
		if (!Array.isArray(result.relays)) throw invalid();
		relays = [];
		for (const entry of result.relays) {
			const relay = parseRelay(entry);
			if (!relay) throw invalid();
			relays.push(relay);
		}
	}
	return { asks, keyUsable: result.keyUsable, consents, relays };
}

/** What a prompt's ask answers: the ask, and the code the backend chose for
 * the prompt, once it shows. */
export interface ClientLinkAsked {
	readonly askId: string;
	readonly code: string;
}

function asked(result: unknown): ClientLinkAsked {
	const answer = asRecord(result);
	const code = answer?.code;
	const askId = answer?.askId;
	if (
		typeof code !== "string" ||
		!/^\d{4}$/.test(code) ||
		typeof askId !== "string"
	) {
		throw invalid();
	}
	return { askId, code };
}

/** macOS: has the backend show the system's prompt, and answers with the
 * code it chose for that prompt once the prompt is showing. */
export async function askClientLinkConsent(
	profileId: string,
	scope: ClientLinkScope,
	invokeCommand?: DureBackendInvoke,
): Promise<ClientLinkAsked> {
	const response = await requester(invokeCommand)(
		"client_link.consent.ask",
		{ schemaVersion: 1, profileId, scope },
		{ kind: "complete_selected_snapshot" },
	);
	return asked(response.result);
}

/** Whether keeping a consent dropped every other one: it ends a retired
 * consent key's retirement. */
function recorded(result: unknown): { readonly othersDropped: boolean } {
	const othersDropped = asRecord(result)?.othersDropped;
	if (typeof othersDropped !== "boolean") throw invalid();
	return { othersDropped };
}

/** macOS: waits for the person's answer at the prompt `askId` showed, a
 * profile's or a relay's. */
export async function waitClientLinkConsent(
	askId: string,
	invokeCommand?: DureBackendInvoke,
): Promise<{ readonly othersDropped: boolean }> {
	const response = await requester(invokeCommand)(
		"client_link.consent.wait",
		{ schemaVersion: 1, askId },
		{ kind: "complete_selected_snapshot" },
	);
	return recorded(response.result);
}

/** Linux and Windows: gives consent with the profile's host, as the person
 * typed it. The backend checks it against the profile. */
export async function putClientLinkConsent(
	profileId: string,
	scope: ClientLinkScope,
	typedHost: string,
	invokeCommand?: DureBackendInvoke,
): Promise<{ readonly othersDropped: boolean }> {
	const response = await requester(invokeCommand)(
		"client_link.consent.put",
		{ schemaVersion: 1, profileId, scope, typedHost },
		{ kind: "complete_selected_snapshot" },
	);
	return recorded(response.result);
}

/** Withdraws the consent, from anywhere: nothing more from there reaches
 * an agent here, and what waits as a Chat agent's queued input is taken
 * back. `othersStopped`: the backend couldn't read its consent key, so the
 * other consents no longer hold either. */
export async function removeClientLinkConsent(
	profileId: string,
	invokeCommand?: DureBackendInvoke,
): Promise<{ readonly othersStopped: boolean }> {
	const response = await requester(invokeCommand)(
		"client_link.consent.remove",
		{ schemaVersion: 1, profileId },
		{ kind: "complete_selected_snapshot" },
	);
	const othersStopped = asRecord(response.result)?.othersStopped;
	if (typeof othersStopped !== "boolean") throw invalid();
	return { othersStopped };
}

/** macOS: has the backend show the system's prompt for the relay from
 * `from` to `to`, which names both servers and both profiles, and answers
 * with its code; the answer comes as a consent's does
 * ({@link waitClientLinkConsent}). */
export async function askClientLinkRelay(
	from: string,
	to: string,
	invokeCommand?: DureBackendInvoke,
): Promise<ClientLinkAsked> {
	const response = await requester(invokeCommand)(
		"client_link.relay.ask",
		{ schemaVersion: 1, fromProfileId: from, toProfileId: to },
		{ kind: "complete_selected_snapshot" },
	);
	return asked(response.result);
}

/** Linux and Windows: gives the relay's consent with the host of the
 * backend it goes to, as the person typed it. The backend checks it. */
export async function putClientLinkRelay(
	from: string,
	to: string,
	typedHost: string,
	invokeCommand?: DureBackendInvoke,
): Promise<{ readonly othersDropped: boolean }> {
	const response = await requester(invokeCommand)(
		"client_link.relay.put",
		{ schemaVersion: 1, fromProfileId: from, toProfileId: to, typedHost },
		{ kind: "complete_selected_snapshot" },
	);
	return recorded(response.result);
}

/** Withdraws the relay's consent, from anywhere: nothing more passes from
 * `from` to `to`, and what is held for it settles not delivered.
 * `othersStopped`, as for a profile's. */
export async function removeClientLinkRelay(
	from: string,
	to: string,
	invokeCommand?: DureBackendInvoke,
): Promise<{ readonly othersStopped: boolean }> {
	const response = await requester(invokeCommand)(
		"client_link.relay.remove",
		{ schemaVersion: 1, fromProfileId: from, toProfileId: to },
		{ kind: "complete_selected_snapshot" },
	);
	const othersStopped = asRecord(response.result)?.othersStopped;
	if (typeof othersStopped !== "boolean") throw invalid();
	return { othersStopped };
}

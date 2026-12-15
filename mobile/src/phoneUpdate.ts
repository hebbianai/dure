/**
 * When this phone should be updated (#1923).
 *
 * A paired computer's hub states the newest phone feature it serves
 * (`NEWEST_PHONE_FEATURE` in `dure_hub_protocol::hello`). The phone's Rust
 * half passes that number on only while it is newer than this version shows,
 * as `newer_phone_feature`. What is out of date is this phone, so Home says
 * it in one quiet line however many computers are ahead, naming them. The
 * person may put the line away; it comes back when one of them serves
 * something newer again, naming only those. A computer that predates the
 * number says nothing, so the phone stays quiet there too. Where the phone
 * updates from a store, the line also waits until the store lists a newer
 * version (`appStore.ts`), so it never points at an update that isn't there.
 */

import type { PhoneUpdateSource } from "./appStore";

const STORAGE_KEY = "dure.phoneUpdate.v1";

/** What a computer's answer carries for this (Rust `HubProbe::newer_phone_feature`). */
export interface PhoneUpdateWire {
	/** The newest phone feature the computer serves, sent only while this phone shows less. */
	readonly newer_phone_feature?: number;
}

/** A paired computer as far as this reads it: its `HubSessions`. */
interface AnsweredComputer {
	readonly hubId: string;
	readonly hubLabel: string;
	readonly newerPhoneFeature?: number;
}

/** A computer that has features this version of Dure can't show. */
interface ComputerAhead {
	readonly hubId: string;
	readonly computer: string;
	/** The newest phone feature it serves: what putting the line away is kept against. */
	readonly feature: number;
}

/** Home's one line: the computers it names, by name. Never empty. */
export interface PhoneUpdateNotice {
	readonly computers: readonly ComputerAhead[];
}

/** The newest phone feature the person put away, by computer. */
type Dismissed = Readonly<Record<string, number>>;

function loadDismissed(storage: Pick<Storage, "getItem">): Dismissed {
	try {
		const value: unknown = JSON.parse(storage.getItem(STORAGE_KEY) ?? "null");
		if (!value || typeof value !== "object" || Array.isArray(value)) return {};
		return Object.fromEntries(
			Object.entries(value).filter(([, feature]) => Number.isInteger(feature)),
		);
	} catch {
		return {};
	}
}

/**
 * The line, if it stands: the computers that serve a phone feature newer than
 * this version shows and newer than the one the person put away for each, by
 * name, once `source` has a newer version or has no store to wait for. The
 * order stays put while their answers come in one by one.
 */
export function phoneUpdateNotice(
	hubs: readonly AnsweredComputer[],
	source: PhoneUpdateSource,
	storage: Pick<Storage, "getItem"> = localStorage,
): PhoneUpdateNotice | undefined {
	if (source.page && !source.newer) return undefined;
	const dismissed = loadDismissed(storage);
	const computers = hubs
		.flatMap((hub) => {
			const feature = hub.newerPhoneFeature;
			return feature !== undefined && feature > (dismissed[hub.hubId] ?? 0)
				? [{ hubId: hub.hubId, computer: hub.hubLabel, feature }]
				: [];
		})
		.sort(
			(left, right) =>
				left.computer.localeCompare(right.computer, "ko") ||
				left.hubId.localeCompare(right.hubId, "ko"),
		);
	return computers.length > 0 ? { computers } : undefined;
}

/**
 * What the line says, as a message and its values: one computer by name, two
 * by both names, and more by the first name and how many others.
 */
export function phoneUpdateMessage({ computers }: PhoneUpdateNotice): {
	readonly id: string;
	readonly values: Readonly<Record<string, string | number>>;
} {
	const [first, second] = computers;
	if (!second) return { id: "home.phoneUpdate.one", values: { computer: first.computer } };
	if (computers.length === 2)
		return {
			id: "home.phoneUpdate.two",
			values: { first: first.computer, second: second.computer },
		};
	return {
		id: "home.phoneUpdate.many",
		values: { computer: first.computer, others: computers.length - 1 },
	};
}

/** Puts the line away for every computer it names, each until it serves a newer phone feature. */
export function savePhoneUpdateDismissal(
	notice: PhoneUpdateNotice,
	storage: Pick<Storage, "getItem" | "setItem"> = localStorage,
): void {
	const putAway = Object.fromEntries(
		notice.computers.map(({ hubId, feature }) => [hubId, feature]),
	);
	try {
		storage.setItem(STORAGE_KEY, JSON.stringify({ ...loadDismissed(storage), ...putAway }));
	} catch {
		// The line comes back on the next draw; nothing else depends on it.
	}
}

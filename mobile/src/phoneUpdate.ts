/**
 * When this phone should be updated (#1923).
 *
 * A paired computer's hub states the newest phone feature it serves
 * (`NEWEST_PHONE_FEATURE` in `dure_hub_protocol::hello`). The phone's Rust
 * half passes that number on only while it is newer than this version shows,
 * as `newer_phone_feature`. Home then says it once for that computer, quietly,
 * and the person may put the line away until the computer serves something
 * newer again. A computer that predates the number says nothing, so the
 * phone stays quiet there too.
 */

import { APP_STORE_URL } from "./openExternal";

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
export interface PhoneUpdateNotice {
	readonly hubId: string;
	readonly computer: string;
	/** The newest phone feature it serves: what putting the line away is kept against. */
	readonly feature: number;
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
 * The computers whose line stands, by name: each serves a phone feature newer
 * than this version shows and newer than the one the person put away for it.
 * The order stays put while the computers' answers come in one by one.
 */
export function phoneUpdateNotices(
	hubs: readonly AnsweredComputer[],
	storage: Pick<Storage, "getItem"> = localStorage,
): PhoneUpdateNotice[] {
	const dismissed = loadDismissed(storage);
	return hubs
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
}

/** Puts a computer's line away until it serves a newer phone feature. */
export function savePhoneUpdateDismissal(
	notice: PhoneUpdateNotice,
	storage: Pick<Storage, "getItem" | "setItem"> = localStorage,
): void {
	try {
		storage.setItem(
			STORAGE_KEY,
			JSON.stringify({ ...loadDismissed(storage), [notice.hubId]: notice.feature }),
		);
	} catch {
		// The line comes back on the next draw; nothing else depends on it.
	}
}

/**
 * Where this phone's Dure updates from: its App Store page, which iOS opens
 * in the App Store. None on Android, where Dure has no store listing.
 */
export function phoneStoreUrl(userAgent: string = navigator.userAgent): string | undefined {
	return /Android/i.test(userAgent) ? undefined : APP_STORE_URL;
}

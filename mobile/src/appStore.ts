/**
 * Dure's App Store listing, as this phone last read it (#1923).
 *
 * The phone asks Apple's public lookup for Dure's bundle id and nothing
 * else, at most once a day, from the WebView: the app's CSP lets it reach
 * that one host (`connect-src` in `src-tauri/tauri.conf.json`), and Apple
 * answers any origin. What it reads waits in the WebView's storage, so the
 * screens read it as they draw. A failed or offline read changes nothing,
 * says nothing and holds nothing up; it is tried again an hour later.
 *
 * There is no Wi-Fi-only gate: the WebView cannot tell Wi-Fi from cellular,
 * and the answer is a few kilobytes once a day.
 */

import packageMetadata from "../package.json";
import { APP_STORE_URL } from "./openExternal";

const LOOKUP_URL = "https://itunes.apple.com/lookup?bundleId=dev.hebbian.ide.mobile";
const STORAGE_KEY = "dure.appStore.v1";
const READ_EVERY_MS = 24 * 60 * 60 * 1000;
const RETRY_AFTER_MS = 60 * 60 * 1000;
/** A release version as the store and `package.json` write it. */
const VERSION = /^\d+(\.\d+){0,3}$/;

/** What the last reads found: the version listed, and when it was read or last failed. */
interface Listing {
	readonly version?: string;
	readonly readAt?: number;
	readonly failedAt?: number;
}

function load(storage: Pick<Storage, "getItem">): Listing {
	try {
		const value: unknown = JSON.parse(storage.getItem(STORAGE_KEY) ?? "null");
		if (!value || typeof value !== "object") return {};
		const { version, readAt, failedAt } = value as Record<string, unknown>;
		return {
			...(typeof version === "string" && VERSION.test(version) ? { version } : {}),
			...(typeof readAt === "number" ? { readAt } : {}),
			...(typeof failedAt === "number" ? { failedAt } : {}),
		};
	} catch {
		return {};
	}
}

function save(storage: Pick<Storage, "setItem">, listing: Listing): void {
	try {
		storage.setItem(STORAGE_KEY, JSON.stringify(listing));
	} catch {
		// Read again next time; nothing else depends on it.
	}
}

/** Whether `candidate` comes after `installed`, comparing the dotted numbers part by part. */
function isLater(candidate: string, installed: string): boolean {
	const left = candidate.split(".").map(Number);
	const right = installed.split(".").map(Number);
	for (let index = 0; index < Math.max(left.length, right.length); index += 1) {
		const difference = (left[index] ?? 0) - (right[index] ?? 0);
		if (difference !== 0) return difference > 0;
	}
	return false;
}

/** Every phone Dure runs on gets it from the App Store, except Android, which has no listing. */
function fromAppStore(userAgent: string): boolean {
	return !/Android/i.test(userAgent);
}

/** Where this phone's Dure updates from, and what the store has that it doesn't. */
export interface PhoneUpdateSource {
	/** The store page Update opens. None on Android, where Dure has no store listing. */
	readonly page?: string;
	/** The version the store lists, while it is later than this phone's, as last read. */
	readonly newer?: string;
}

export function phoneUpdateSource({
	userAgent = navigator.userAgent,
	installed = packageMetadata.version,
	storage = localStorage,
}: {
	readonly userAgent?: string;
	readonly installed?: string;
	readonly storage?: Pick<Storage, "getItem">;
} = {}): PhoneUpdateSource {
	if (!fromAppStore(userAgent)) return {};
	const { version } = load(storage);
	return version && isLater(version, installed)
		? { page: APP_STORE_URL, newer: version }
		: { page: APP_STORE_URL };
}

/** The version a lookup answer lists for Dure. None when the store does not list it. */
function listedVersion(answer: unknown): string | undefined {
	const results = (answer as { results?: unknown } | null)?.results;
	const first: unknown = Array.isArray(results) ? results[0] : undefined;
	const version = (first as { version?: unknown } | undefined)?.version;
	return typeof version === "string" && VERSION.test(version) ? version : undefined;
}

interface StoreRead {
	readonly fetch?: typeof globalThis.fetch;
	readonly storage?: Pick<Storage, "getItem" | "setItem">;
	readonly now?: number;
	readonly userAgent?: string;
}

/**
 * Reads the store's listing when it is due: a day after the last read, or an
 * hour after a failed one. Resolves whether the version it lists changed.
 * Never rejects.
 */
export async function readAppStore({
	fetch = (input, init) => globalThis.fetch(input, init),
	storage = localStorage,
	now = Date.now(),
	userAgent = navigator.userAgent,
}: StoreRead = {}): Promise<boolean> {
	if (!fromAppStore(userAgent)) return false;
	const last = load(storage);
	if (now - (last.readAt ?? Number.NEGATIVE_INFINITY) < READ_EVERY_MS) return false;
	if (now - (last.failedAt ?? Number.NEGATIVE_INFINITY) < RETRY_AFTER_MS) return false;
	try {
		const response = await fetch(LOOKUP_URL, {
			cache: "no-store",
			credentials: "omit",
			referrerPolicy: "no-referrer",
		});
		if (!response.ok) throw new Error(`lookup answered ${response.status}`);
		const version = listedVersion(await response.json());
		save(storage, { ...(version ? { version } : {}), readAt: now });
		return version !== last.version;
	} catch {
		save(storage, { ...last, failedAt: now });
		return false;
	}
}

/**
 * Reads the store now and each time the app comes to the front, as often as
 * `readAppStore` allows, and tells `changed` when the version it lists moved.
 * Returns what stops it.
 */
export function watchAppStore(changed: () => void, read: StoreRead = {}): () => void {
	let stopped = false;
	const check = () => {
		if (document.visibilityState !== "visible") return;
		void readAppStore(read).then((moved) => {
			if (moved && !stopped) changed();
		});
	};
	check();
	document.addEventListener("visibilitychange", check);
	return () => {
		stopped = true;
		document.removeEventListener("visibilitychange", check);
	};
}

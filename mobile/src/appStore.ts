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
 *
 * A build installed from TestFlight has no listing to read: TestFlight is
 * ahead of the store. Its Update opens TestFlight, and nothing is asked.
 */

import packageMetadata from "../package.json";
import { type InstallSource, ipc } from "./ipc";
import { APP_STORE_URL, TESTFLIGHT_URL } from "./openExternal";

const LOOKUP_URL = "https://itunes.apple.com/lookup?bundleId=dev.hebbian.ide.mobile";
const STORAGE_KEY = "dure.appStore.v1";
const READ_EVERY_MS = 24 * 60 * 60 * 1000;
const RETRY_AFTER_MS = 60 * 60 * 1000;
/** How long one read may take, answer included. */
const READ_TIMEOUT_MS = 10_000;
/** The most of an answer read. Apple's is about 8 KB; more is not an answer for Dure. */
const ANSWER_LIMIT_BYTES = 64 * 1024;
/**
 * A release version as the store and `package.json` write it: up to four short
 * numbers. Settings shows it, so nothing else from an answer can reach the screen.
 */
const VERSION = /^\d{1,4}(\.\d{1,4}){0,3}$/;

/**
 * What the last reads found: the version listed and when it was read or last
 * failed, and where this copy of Dure came from as the phone last said.
 */
interface Listing {
	readonly version?: string;
	readonly readAt?: number;
	readonly failedAt?: number;
	readonly installedFrom?: InstallSource;
}

const INSTALL_SOURCES: readonly InstallSource[] = ["app_store", "testflight", "unknown"];

function load(storage: Pick<Storage, "getItem">): Listing {
	try {
		const value: unknown = JSON.parse(storage.getItem(STORAGE_KEY) ?? "null");
		if (!value || typeof value !== "object") return {};
		const { version, readAt, failedAt, installedFrom } = value as Record<string, unknown>;
		return {
			...(typeof version === "string" && VERSION.test(version) ? { version } : {}),
			...(typeof readAt === "number" ? { readAt } : {}),
			...(typeof failedAt === "number" ? { failedAt } : {}),
			...(INSTALL_SOURCES.find((source) => source === installedFrom)
				? { installedFrom: installedFrom as InstallSource }
				: {}),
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

/** Android has no store listing, and nowhere for Update to go. */
function onAndroid(userAgent: string): boolean {
	return /Android/i.test(userAgent);
}

/** Where this phone's Dure updates from, and what the store has that it doesn't. */
export interface PhoneUpdateSource {
	/** The page Update opens: the App Store's, or TestFlight's for a build from there. None on Android. */
	readonly page?: string;
	/** What the App Store lists, for a phone that came from it: its version, while later than this phone's. */
	readonly store?: { readonly newer?: string };
}

/** Whether Home's line waits: this phone came from the App Store, which lists nothing newer yet. */
export function waitsForStore(source: PhoneUpdateSource): boolean {
	return source.store !== undefined && source.store.newer === undefined;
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
	if (onAndroid(userAgent)) return {};
	const { version, installedFrom } = load(storage);
	if (installedFrom === "testflight") return { page: TESTFLIGHT_URL };
	return {
		page: APP_STORE_URL,
		store: version && isLater(version, installed) ? { newer: version } : {},
	};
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
	/** Where this copy of Dure came from, as the phone's native half says. */
	readonly installedFrom?: () => Promise<InstallSource>;
}

/** How long ago `at` was. A time ahead of the clock (the clock was set back) is long ago. */
function since(at: number | undefined, now: number): number {
	return at === undefined || at > now ? Number.POSITIVE_INFINITY : now - at;
}

/** The answer's text, read no further than `limit` bytes; past that, a failure. */
async function boundedText(response: Response, limit: number): Promise<string> {
	if (Number(response.headers.get("content-length")) > limit) throw new Error("answer too large");
	const reader = response.body?.getReader();
	if (!reader) {
		const text = await response.text();
		if (new TextEncoder().encode(text).byteLength > limit) throw new Error("answer too large");
		return text;
	}
	const chunks: Uint8Array[] = [];
	let size = 0;
	for (let part = await reader.read(); !part.done; part = await reader.read()) {
		size += part.value.byteLength;
		if (size > limit) {
			await reader.cancel();
			throw new Error("answer too large");
		}
		chunks.push(part.value);
	}
	const bytes = new Uint8Array(size);
	let at = 0;
	for (const chunk of chunks) {
		bytes.set(chunk, at);
		at += chunk.byteLength;
	}
	return new TextDecoder().decode(bytes);
}

/**
 * Reads the store's listing when it is due: a day after the last read, or an
 * hour after a failed one. One read takes at most `READ_TIMEOUT_MS` and
 * `ANSWER_LIMIT_BYTES`, and only its `version` is kept. Resolves whether the
 * version it lists changed. Never rejects.
 */
export async function readAppStore({
	fetch = (input, init) => globalThis.fetch(input, init),
	storage = localStorage,
	now = Date.now(),
	userAgent = navigator.userAgent,
}: StoreRead = {}): Promise<boolean> {
	const last = load(storage);
	if (onAndroid(userAgent) || last.installedFrom === "testflight") return false;
	if (since(last.readAt, now) < READ_EVERY_MS || since(last.failedAt, now) < RETRY_AFTER_MS) return false;
	// A timer rather than `AbortSignal.timeout`, which iOS 15 lacks.
	const abort = new AbortController();
	const timer = setTimeout(() => abort.abort(), READ_TIMEOUT_MS);
	try {
		const response = await fetch(LOOKUP_URL, {
			cache: "no-store",
			credentials: "omit",
			referrerPolicy: "no-referrer",
			signal: abort.signal,
		});
		if (!response.ok) throw new Error(`lookup answered ${response.status}`);
		const version = listedVersion(JSON.parse(await boundedText(response, ANSWER_LIMIT_BYTES)));
		const { installedFrom } = last;
		save(storage, { ...(version ? { version } : {}), readAt: now, ...(installedFrom ? { installedFrom } : {}) });
		return version !== last.version;
	} catch {
		save(storage, { ...last, failedAt: now });
		return false;
	} finally {
		clearTimeout(timer);
	}
}

/** The native half's answer to where this copy came from. */
async function askInstallSource(): Promise<InstallSource> {
	return (await ipc.runtimeInfo()).install_source;
}

/**
 * Keeps where this copy of Dure came from, as the native half says, and
 * resolves whether that changed. A phone that cannot say keeps what it knew.
 */
async function learnInstallSource({
	installedFrom = askInstallSource,
	storage = localStorage,
}: StoreRead): Promise<boolean> {
	let source: InstallSource;
	try {
		source = await installedFrom();
	} catch {
		return false;
	}
	const last = load(storage);
	if (last.installedFrom === source) return false;
	save(storage, { ...last, installedFrom: source });
	return true;
}

/**
 * Learns where this copy came from, then reads the store now and each time
 * the app comes to the front, as often as `readAppStore` allows, and tells
 * `changed` when either moved.
 * Only Home and Settings show it, so `changed` need redraw no other screen:
 * a redraw there would take the keyboard from a terminal or a chat. Returns
 * what stops it.
 */
export function watchAppStore(changed: () => void, read: StoreRead = {}): () => void {
	let stopped = false;
	// Asked once a run, and before the first read: it decides whether there is a store to read.
	let learning: Promise<boolean> | undefined = learnInstallSource(read);
	// One read at a time: the app can come to the front again before an answer.
	let reading = false;
	const check = () => {
		if (reading || document.visibilityState !== "visible") return;
		reading = true;
		const learned = learning ?? Promise.resolve(false);
		learning = undefined;
		void learned
			.then(async (sourceMoved) => (await readAppStore(read)) || sourceMoved)
			.then((moved) => {
				reading = false;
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

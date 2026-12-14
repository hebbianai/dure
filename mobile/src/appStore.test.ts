import { describe, expect, it, vi } from "vitest";
import tauriConfig from "../src-tauri/tauri.conf.json";
import { phoneUpdateSource, readAppStore, watchAppStore } from "./appStore";
import { APP_STORE_URL, TESTFLIGHT_URL } from "./openExternal";

const IPHONE =
	"Mozilla/5.0 (iPhone; CPU iPhone OS 27_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148";
const ANDROID = "Mozilla/5.0 (Linux; Android 16; SM-S928N Build/BP2A; wv) AppleWebKit/537.36";
const DAY = 24 * 60 * 60 * 1000;
/** The App Store, listing nothing later than this phone. */
const NOTHING_NEWER = { page: APP_STORE_URL, store: {} };
const HOUR = 60 * 60 * 1000;

function memoryStorage(): Pick<Storage, "getItem" | "setItem"> {
	const values = new Map<string, string>();
	return {
		getItem: (key) => values.get(key) ?? null,
		setItem: (key, value) => {
			values.set(key, value);
		},
	};
}

/** Apple's lookup, answering with `version` listed, or with nothing listed. */
function lookup(version?: string) {
	return vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) =>
		Response.json({ resultCount: version ? 1 : 0, results: version ? [{ version, bundleId: "dev.hebbian.ide.mobile" }] : [] }),
	);
}

describe("readAppStore", () => {
	it("asks Apple's lookup for Dure's bundle id and nothing else, without cookies or referrer", async () => {
		const fetch = lookup("0.1.13");
		await readAppStore({ fetch, storage: memoryStorage(), now: 0, userAgent: IPHONE });

		const [input, init] = fetch.mock.calls[0];
		expect(String(input)).toBe("https://itunes.apple.com/lookup?bundleId=dev.hebbian.ide.mobile");
		expect(init).toMatchObject({ credentials: "omit", referrerPolicy: "no-referrer" });
	});

	it("reads at most once a day, and says when the version it lists moved", async () => {
		const storage = memoryStorage();
		const fetch = lookup("0.1.13");
		const read = (now: number, answer = fetch) => readAppStore({ fetch: answer, storage, now, userAgent: IPHONE });

		expect(await read(0)).toBe(true);
		expect(await read(DAY - 1)).toBe(false);
		expect(fetch).toHaveBeenCalledTimes(1);
		expect(await read(DAY)).toBe(false);
		expect(fetch).toHaveBeenCalledTimes(2);
		expect(await read(2 * DAY, lookup("0.1.14"))).toBe(true);
	});

	it("keeps what it read when a read fails, and tries again an hour later", async () => {
		const storage = memoryStorage();
		await readAppStore({ fetch: lookup("0.1.13"), storage, now: 0, userAgent: IPHONE });
		const offline = vi.fn(async () => {
			throw new TypeError("The Internet connection appears to be offline.");
		});

		expect(await readAppStore({ fetch: offline, storage, now: DAY, userAgent: IPHONE })).toBe(false);
		expect(phoneUpdateSource({ userAgent: IPHONE, installed: "0.1.12", storage }).store?.newer).toBe("0.1.13");
		await readAppStore({ fetch: offline, storage, now: DAY + HOUR - 1, userAgent: IPHONE });
		expect(offline).toHaveBeenCalledTimes(1);
		await readAppStore({ fetch: lookup("0.1.13"), storage, now: DAY + HOUR, userAgent: IPHONE });
		expect(storage.getItem("dure.appStore.v1")).toContain(`"readAt":${DAY + HOUR}`);
	});

	it("reads again when the clock was set back past the last read", async () => {
		const storage = memoryStorage();
		const fetch = lookup("0.1.13");
		await readAppStore({ fetch, storage, now: 365 * DAY, userAgent: IPHONE });
		await readAppStore({ fetch, storage, now: 2 * DAY, userAgent: IPHONE });
		expect(fetch).toHaveBeenCalledTimes(2);
	});

	it.each([
		["an error status", async () => new Response("", { status: 503 })],
		["an answer that is not JSON", async () => new Response("<html>")],
	])("reads %s as a failed read", async (_name, answer) => {
		const storage = memoryStorage();
		expect(await readAppStore({ fetch: vi.fn(answer), storage, now: 0, userAgent: IPHONE })).toBe(false);
		expect(phoneUpdateSource({ userAgent: IPHONE, installed: "0.1.12", storage })).toEqual(NOTHING_NEWER);
	});

	it("gives up on a read after ten seconds, silently, and waits an hour", async () => {
		vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
		try {
			const storage = memoryStorage();
			const hanging = vi.fn(
				(_input: RequestInfo | URL, init?: RequestInit) =>
					new Promise<Response>((_resolve, reject) =>
						init?.signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError"))),
					),
			);
			const read = readAppStore({ fetch: hanging, storage, now: 0, userAgent: IPHONE });
			await vi.advanceTimersByTimeAsync(10_000);
			expect(await read).toBe(false);
			expect(phoneUpdateSource({ userAgent: IPHONE, installed: "0.1.12", storage })).toEqual(NOTHING_NEWER);
			await readAppStore({ fetch: hanging, storage, now: HOUR - 1, userAgent: IPHONE });
			expect(hanging).toHaveBeenCalledTimes(1);
		} finally {
			vi.useRealTimers();
		}
	});

	it.each([
		["says it is larger than 64 KiB", () => new Response("{}", { headers: { "content-length": String(65 * 1024) } })],
		[
			"runs past 64 KiB",
			() => Response.json({ results: [{ version: "0.1.13", description: "x".repeat(65 * 1024) }] }),
		],
	])("reads an answer that %s as a failed read", async (_name, answer) => {
		const storage = memoryStorage();
		expect(await readAppStore({ fetch: vi.fn(async () => answer()), storage, now: 0, userAgent: IPHONE })).toBe(false);
		expect(phoneUpdateSource({ userAgent: IPHONE, installed: "0.1.12", storage })).toEqual(NOTHING_NEWER);
	});

	it("keeps only a short dotted version from an answer, and never its links", async () => {
		const storage = memoryStorage();
		const answer = (version: string) =>
			vi.fn(async () =>
				Response.json({ results: [{ version, trackViewUrl: "https://example.invalid/elsewhere" }] }),
			);
		await readAppStore({ fetch: answer("0.1.13"), storage, now: 0, userAgent: IPHONE });
		expect(phoneUpdateSource({ userAgent: IPHONE, installed: "0.1.12", storage })).toEqual({
			page: APP_STORE_URL,
			store: { newer: "0.1.13" },
		});
		expect(storage.getItem("dure.appStore.v1")).not.toContain("example.invalid");
		for (const [index, version] of ["12345.1", "1.2.3.4.5", "0.1.13 beta", "<b>1</b>"].entries()) {
			const odd = memoryStorage();
			await readAppStore({ fetch: answer(version), storage: odd, now: index, userAgent: IPHONE });
			expect(phoneUpdateSource({ userAgent: IPHONE, installed: "0.0.1", storage: odd }), version).toEqual(NOTHING_NEWER);
		}
	});

	it("never asks on Android, where Dure has no store listing", async () => {
		const fetch = lookup("0.1.13");
		expect(await readAppStore({ fetch, storage: memoryStorage(), now: 0, userAgent: ANDROID })).toBe(false);
		expect(fetch).not.toHaveBeenCalled();
	});
});

describe("phoneUpdateSource", () => {
	async function listed(version?: string) {
		const storage = memoryStorage();
		await readAppStore({ fetch: lookup(version), storage, now: 0, userAgent: IPHONE });
		return storage;
	}

	it("names the store's version only while it is later than this phone's, by number", async () => {
		const storage = await listed("0.1.10");
		expect(phoneUpdateSource({ userAgent: IPHONE, installed: "0.1.9", storage })).toEqual({
			page: APP_STORE_URL,
			store: { newer: "0.1.10" },
		});
		for (const installed of ["0.1.10", "0.1.12", "0.2"]) {
			expect(phoneUpdateSource({ userAgent: IPHONE, installed, storage }), installed).toEqual(NOTHING_NEWER);
		}
	});

	it("knows of nothing newer before a read, or when the store lists nothing", async () => {
		expect(phoneUpdateSource({ userAgent: IPHONE, installed: "0.1.12", storage: memoryStorage() })).toEqual(NOTHING_NEWER);
		expect(phoneUpdateSource({ userAgent: IPHONE, installed: "0.1.12", storage: await listed() })).toEqual(NOTHING_NEWER);
	});

	it("has no store on Android", async () => {
		expect(phoneUpdateSource({ userAgent: ANDROID, installed: "0.1.9", storage: await listed("0.1.10") })).toEqual({});
	});
});

describe("watchAppStore", () => {
	it("reads at once and when the app comes back to the front, and stops when told", async () => {
		const storage = memoryStorage();
		let now = 0;
		const fetch = lookup("0.1.13");
		const changed = vi.fn();
		const read = { fetch, storage, userAgent: IPHONE, get now() { return now; } };
		const stop = watchAppStore(changed, read);
		await vi.waitFor(() => expect(changed).toHaveBeenCalledTimes(1));

		now = 2 * DAY;
		fetch.mockImplementation(async () => Response.json({ results: [{ version: "0.1.14" }] }));
		document.dispatchEvent(new Event("visibilitychange"));
		await vi.waitFor(() => expect(changed).toHaveBeenCalledTimes(2));

		// The app comes to the front twice before an answer: one read.
		now = 4 * DAY;
		let answer: (response: Response) => void = () => {};
		fetch.mockImplementation(() => new Promise<Response>((resolve) => { answer = resolve; }));
		document.dispatchEvent(new Event("visibilitychange"));
		document.dispatchEvent(new Event("visibilitychange"));
		await vi.waitFor(() => expect(fetch).toHaveBeenCalledTimes(3));
		await new Promise((resolve) => setTimeout(resolve, 10));
		expect(fetch).toHaveBeenCalledTimes(3);
		answer(Response.json({ results: [{ version: "0.1.14" }] }));
		await new Promise((resolve) => setTimeout(resolve, 10));

		stop();
		now = 6 * DAY;
		fetch.mockImplementation(async () => Response.json({ results: [{ version: "0.1.15" }] }));
		document.dispatchEvent(new Event("visibilitychange"));
		await new Promise((resolve) => setTimeout(resolve, 10));
		expect(fetch).toHaveBeenCalledTimes(3);
		expect(changed).toHaveBeenCalledTimes(2);
	});
});

describe("a build from TestFlight", () => {
	const settle = () => new Promise((resolve) => setTimeout(resolve, 10));

	it("opens TestFlight, waits for no store, and never asks Apple's lookup", async () => {
		const storage = memoryStorage();
		const fetch = lookup("0.1.13");
		const changed = vi.fn();
		const stop = watchAppStore(changed, {
			fetch,
			storage,
			now: 0,
			userAgent: IPHONE,
			installedFrom: async () => "testflight",
		});
		await vi.waitFor(() => expect(changed).toHaveBeenCalledTimes(1));
		stop();

		expect(fetch).not.toHaveBeenCalled();
		expect(phoneUpdateSource({ userAgent: IPHONE, installed: "0.1.12", storage })).toEqual({ page: TESTFLIGHT_URL });
		expect(await readAppStore({ fetch, storage, now: 0, userAgent: IPHONE })).toBe(false);
		expect(fetch).not.toHaveBeenCalled();
	});

	it("goes back to the App Store when the phone says it came from there, keeping what it reads", async () => {
		const storage = memoryStorage();
		const fetch = lookup("0.1.13");
		const watch = (installedFrom: () => Promise<"app_store" | "testflight">) => {
			const stop = watchAppStore(() => {}, { fetch, storage, now: 0, userAgent: IPHONE, installedFrom });
			return settle().then(stop);
		};
		await watch(async () => "testflight");
		await watch(async () => "app_store");

		expect(fetch).toHaveBeenCalledTimes(1);
		expect(phoneUpdateSource({ userAgent: IPHONE, installed: "0.1.12", storage })).toEqual({
			page: APP_STORE_URL,
			store: { newer: "0.1.13" },
		});
		expect(storage.getItem("dure.appStore.v1")).toContain('"installedFrom":"app_store"');
	});

	it("learns it again after Reset device wiped what was kept, before any read", async () => {
		const values = new Map<string, string>();
		const storage = {
			getItem: (key: string) => values.get(key) ?? null,
			setItem: (key: string, value: string) => {
				values.set(key, value);
			},
		};
		const fetch = lookup("0.1.13");
		const stop = watchAppStore(() => {}, {
			fetch,
			storage,
			now: 0,
			userAgent: IPHONE,
			installedFrom: async () => "testflight",
		});
		await settle();
		values.clear();
		document.dispatchEvent(new Event("visibilitychange"));
		await settle();
		stop();

		expect(fetch).not.toHaveBeenCalled();
		expect(phoneUpdateSource({ userAgent: IPHONE, installed: "0.1.12", storage })).toEqual({ page: TESTFLIGHT_URL });
	});

	it("keeps what it knew when the phone cannot say where it came from", async () => {
		const storage = memoryStorage();
		const fetch = lookup("0.1.13");
		const stop = watchAppStore(() => {}, {
			fetch,
			storage,
			now: 0,
			userAgent: IPHONE,
			installedFrom: async () => {
				throw new Error("not a native shell");
			},
		});
		await settle();
		stop();

		expect(fetch).toHaveBeenCalledTimes(1);
		expect(phoneUpdateSource({ userAgent: IPHONE, installed: "0.1.12", storage }).page).toBe(APP_STORE_URL);
	});
});

describe("the phone's content security policy", () => {
	it("lets the WebView reach its own pages and Apple's lookup, and no other host", () => {
		const policy = tauriConfig.app.security.csp;
		const connect = /(?:^|;)\s*connect-src ([^;]+)/.exec(policy)?.[1].trim().split(/\s+/);
		expect(connect).toEqual(["'self'", "https://itunes.apple.com"]);
		expect(policy).toMatch(/(?:^|;)\s*default-src 'self'(;|$)/);
	});
});

import { afterEach, describe, expect, it, vi } from "vitest";
import {
	APP_UPDATE_SOURCE_REF,
	appUpdateCheckSnapshot,
	checkForAppUpdates,
	checkForAppUpdatesInSettings,
	startUpdateChecks,
	subscribeAppUpdateChecks,
} from "@/lib/platform/updater";
import { onOpenSettings } from "@/lib/settings/settingsBus";
import {
	performUpdateNoticeAction,
	resetUpdateNotices,
	updateNoticeSnapshot,
} from "@/lib/updates/updateNotice";
import { RESTART_WOULD_INTERRUPT } from "@/lib/workspace/window/appRestartProtocol";
import { useStore } from "@/store";

const mocks = vi.hoisted(() => ({
	check: vi.fn(),
	relaunch: vi.fn(),
	/** Whether the person is writing when a restart is prepared. */
	writing: false,
}));
// The app reads its feed through the Tauri adapter (#2865).
vi.mock("@/lib/ipc/appUpdateFeed", async (original) => ({
	...(await original<typeof import("@/lib/ipc/appUpdateFeed")>()),
	checkAppUpdateFeed: mocks.check,
}));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: mocks.relaunch }));
vi.mock("@/lib/workspace/window/appRestart", async (original) => ({
	...(await original<typeof import("@/lib/workspace/window/appRestart")>()),
	withPreparedAppRestart: async (
		commit: (verify: () => Promise<void>) => Promise<void>,
	) => {
		if (mocks.writing) throw new Error(RESTART_WOULD_INTERRUPT);
		await commit(async () => {});
	},
}));
function deferred<T>() {
	let resolve!: (value: T) => void;
	let reject!: (error: Error) => void;
	const promise = new Promise<T>((done, fail) => {
		resolve = done;
		reject = fail;
	});
	return { promise, resolve, reject };
}

function release(version: string, download = vi.fn().mockResolvedValue(undefined)) {
	return { currentVersion: "1.0.0", version, download, install: vi.fn().mockResolvedValue(undefined), close: vi.fn().mockResolvedValue(undefined) };
}

/** Serve `version` from the feed. Like the plugin, every check returns a new
 * resource; the first one is the resource the notice keeps. */
function publish(version: string, download?: Parameters<typeof release>[1]) {
	const offered = release(version, download);
	mocks.check.mockResolvedValueOnce(offered).mockImplementation(async () => release(version));
	return offered;
}

afterEach(() => {
	useStore.getState().setUiPrefs({ appUpdateBeta: undefined });
	resetUpdateNotices();
	mocks.writing = false;
	vi.resetAllMocks();
	vi.useRealTimers();
	vi.unstubAllEnvs();
});

describe("a check the person asks for outside Settings", () => {
	it.each([
		{ window: "with Settings", settings: ["updates"], open: false },
		{ window: "without Settings or a side rail", settings: [], open: true },
	])("shows its result in a window $window (#4105)", async ({ settings, open }) => {
		vi.stubGlobal("window", new EventTarget());
		const pages: (string | undefined)[] = [];
		const stop = open ? () => {} : onOpenSettings((page) => pages.push(page));
		publish("1.0.1");
		try {
			checkForAppUpdatesInSettings();
			await checkForAppUpdates();
			await Promise.resolve();
			expect(pages).toEqual(settings);
			expect(updateNoticeSnapshot()).toMatchObject({ open, unresolvedCount: 1 });
		} finally {
			stop();
			vi.unstubAllGlobals();
		}
	});
});

describe("shared app update checks", () => {
	it.each([null, "1.0.2"])("retires the old action before closing its resource for %s", async (version) => {
		const closing = deferred<void>();
		const previous = publish("1.0.1");
		previous.close.mockReturnValue(closing.promise);
		await checkForAppUpdates();
		const next = version ? publish(version) : null;
		if (!next) mocks.check.mockResolvedValueOnce(null);
		const pending = checkForAppUpdates();
		try {
			await vi.waitFor(() => expect(previous.close).toHaveBeenCalledOnce());
			await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
			expect(previous.download).not.toHaveBeenCalled();
			if (next) {
				expect(next.download).toHaveBeenCalledOnce();
				expect(updateNoticeSnapshot().notices[0].revision).toBe(JSON.stringify(["1.0.0", version]));
			} else expect(updateNoticeSnapshot().notices).toHaveLength(0);
		} finally {
			closing.resolve();
			await pending;
		}
	});

	it("lets an action wait for a pending check and keep its release when that check fails", async () => {
		const offered = publish("1.0.1");
		await checkForAppUpdates();
		const pending = deferred<null>();
		mocks.check.mockReturnValueOnce(pending.promise);
		const request = checkForAppUpdates();
		const action = performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		await Promise.resolve();
		expect(offered.download).not.toHaveBeenCalled();
		pending.reject(new Error("late network error"));
		expect(await request).toBe("error");
		await action;
		expect(mocks.check).toHaveBeenCalledTimes(2);
		expect(offered.download).toHaveBeenCalledOnce();
		expect(appUpdateCheckSnapshot()).toBe("available");
		expect(updateNoticeSnapshot().notices[0].phase).toBe("ready");
	});
	it("never queries or schedules stable updates for a worktree release build", async () => {
		vi.stubEnv(
			"VITE_DURE_WORKTREE_RELEASE_PROFILE",
			JSON.stringify({
				sourceChannel: "dev-task-0123456789",
				targetChannel: "release-task-0123456789",
				identifier: "io.hebbian.ade.release.0123456789",
				dataStoreIdentifier: Array(16).fill(42),
			}),
		);
		vi.useFakeTimers();
		const stop = startUpdateChecks();
		expect(await checkForAppUpdates()).toBe("unsupported");
		expect(appUpdateCheckSnapshot()).toBe("unsupported");
		await vi.advanceTimersByTimeAsync(3_600_000);
		expect(mocks.check).not.toHaveBeenCalled();
		expect(vi.getTimerCount()).toBe(0);
		stop();
	});
	it.each([null, "1.0.2"])(
		"lets an action started during a pending check act on its answer %s",
		async (nextVersion) => {
			const offered = publish("1.0.1");
			await checkForAppUpdates();
			const pending = deferred<unknown>();
			mocks.check.mockReturnValueOnce(pending.promise);
			const request = checkForAppUpdates();
			const action = performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
			const newest = nextVersion ? release(nextVersion) : null;
			if (nextVersion) mocks.check.mockImplementation(async () => release(nextVersion));
			pending.resolve(newest);
			expect(await request).toBe(newest ? "available" : "current");
			await action;
			expect(offered.download).not.toHaveBeenCalled();
			expect(offered.close).toHaveBeenCalledOnce();
			if (newest) {
				expect(newest.download).toHaveBeenCalledOnce();
				expect(updateNoticeSnapshot().notices[0]).toMatchObject({
					revision: JSON.stringify(["1.0.0", "1.0.2"]),
					phase: "ready",
				});
			} else {
				expect(updateNoticeSnapshot().notices).toEqual([]);
				expect(appUpdateCheckSnapshot()).toBe("current");
			}
		},
	);

	it("registers one request before notifying subscribers and shares it with automatic checks", async () => {
		vi.useFakeTimers();
		const pending = deferred<null>();
		mocks.check.mockReturnValue(pending.promise);
		let reentrant: ReturnType<typeof checkForAppUpdates> | undefined;
		const unsubscribe = subscribeAppUpdateChecks(() => {
			if (appUpdateCheckSnapshot() === "checking")
				reentrant = checkForAppUpdates();
		});
		const stop = startUpdateChecks();
		try {
			const request = checkForAppUpdates();
			expect(reentrant).toBe(request);
			expect(checkForAppUpdates()).toBe(request);
			await vi.advanceTimersByTimeAsync(30_000);
			expect(mocks.check).toHaveBeenCalledOnce();
			stop();
			pending.resolve(null);
			expect(await request).toBe("current");
			expect(appUpdateCheckSnapshot()).toBe("current");
			await vi.advanceTimersByTimeAsync(3_600_000);
			expect(mocks.check).toHaveBeenCalledOnce();
		} finally {
			stop();
			unsubscribe();
		}
	});

	it("keeps downloading in the notice action, suppresses checks during it, and recovers from failure", async () => {
		const installation = deferred<void>();
		const download = vi.fn(async () => { await installation.promise; throw new Error("download failed"); });
		publish("1.0.1", download);
		expect(await checkForAppUpdates()).toBe("available");
		expect(download).not.toHaveBeenCalled();
		expect(mocks.relaunch).not.toHaveBeenCalled();

		const action = performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		await vi.waitFor(() => expect(download).toHaveBeenCalledOnce());
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(download).toHaveBeenCalledOnce();
		// The action's own re-check is the second request; a check during the download sends none.
		expect(await checkForAppUpdates()).toBe("available");
		expect(mocks.check).toHaveBeenCalledTimes(2);
		installation.resolve();
		await action;
		expect(updateNoticeSnapshot().notices[0]).toMatchObject({
			phase: "failed",
			error: {
				key: "platform.updater.downloadFailed",
				vars: { error: "download failed" },
			},
		});

		// The same release keeps the failed notice and its error for a retry.
		expect(await checkForAppUpdates()).toBe("available");
		expect(updateNoticeSnapshot().notices[0]).toMatchObject({
			phase: "failed",
			error: {
				key: "platform.updater.downloadFailed",
				vars: { error: "download failed" },
			},
		});
		mocks.check.mockRejectedValueOnce(new Error("HTTP 404"));
		expect(await checkForAppUpdates()).toBe("error");
		expect(appUpdateCheckSnapshot()).toBe("error");
		expect(updateNoticeSnapshot().notices[0]?.sourceRef).toBe(
			APP_UPDATE_SOURCE_REF,
		);
		mocks.check.mockResolvedValueOnce(null);
		expect(await checkForAppUpdates()).toBe("current");
		expect(updateNoticeSnapshot().notices).toEqual([]);
	});
});

describe("the Beta and Stable feeds (#2865)", () => {
	const chooseBeta = (on: boolean) => useStore.getState().setUiPrefs({ appUpdateBeta: on });
	const offeredVersion = () => updateNoticeSnapshot().notices[0]?.revision;

	it("reads the Beta feed until the person turns Beta off, then the Stable feed", async () => {
		mocks.check.mockResolvedValue(null);
		await checkForAppUpdates();
		chooseBeta(false);
		await checkForAppUpdates();
		chooseBeta(true);
		await checkForAppUpdates();
		expect(mocks.check.mock.calls).toEqual([[true], [false], [true]]);
	});

	it("replaces an offer from the other feed, even with an older version or none", async () => {
		mocks.check.mockResolvedValueOnce(release("1.0.3"));
		await checkForAppUpdates();
		expect(offeredVersion()).toBe(JSON.stringify(["1.0.0", "1.0.3"]));

		// Stable is behind Beta: its own version is offered, not Beta's.
		chooseBeta(false);
		mocks.check.mockResolvedValueOnce(release("1.0.1"));
		expect(await checkForAppUpdates()).toBe("available");
		expect(offeredVersion()).toBe(JSON.stringify(["1.0.0", "1.0.1"]));

		// On one feed an older version still never replaces the offer.
		mocks.check.mockResolvedValueOnce(release("0.9.9"));
		await checkForAppUpdates();
		expect(offeredVersion()).toBe(JSON.stringify(["1.0.0", "1.0.1"]));

		// Back on Beta with nothing newer there: the Stable offer goes too.
		chooseBeta(true);
		mocks.check.mockResolvedValueOnce(null);
		expect(await checkForAppUpdates()).toBe("current");
		expect(updateNoticeSnapshot().notices).toEqual([]);
	});

	it("never installs the feed the person left, even when the new feed can't be read", async () => {
		const beta = publish("1.0.3");
		mocks.writing = true;
		await checkForAppUpdates();
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(beta.download).toHaveBeenCalledOnce();
		expect(updateNoticeSnapshot().notices).toHaveLength(1);

		// Beta off while the Stable feed can't be read: the downloaded Beta
		// version goes at once, so there is nothing left to install.
		chooseBeta(false);
		mocks.check.mockReset().mockRejectedValue(new Error("HTTP 503"));
		expect(await checkForAppUpdates()).toBe("error");
		expect(updateNoticeSnapshot().notices).toEqual([]);
		expect(beta.close).toHaveBeenCalledOnce();
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(beta.download).toHaveBeenCalledOnce();
	});

	it("stops the download of the feed the person left and never installs it (#4105)", async () => {
		const stopped = deferred<void>();
		const beta = {
			...publish("1.0.3", vi.fn(() => stopped.promise)),
			cancelDownload: vi.fn(async () => stopped.reject(new Error("app_update_cancelled"))),
		};
		mocks.check.mockReset().mockResolvedValueOnce(beta).mockImplementation(async () => release("1.0.3"));
		await checkForAppUpdates();
		const action = performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		await vi.waitFor(() => expect(beta.download).toHaveBeenCalledOnce());

		chooseBeta(false);
		mocks.check.mockReset().mockResolvedValue(null);
		await checkForAppUpdates();
		await action;
		expect(beta.cancelDownload).toHaveBeenCalledOnce();
		expect(beta.install).not.toHaveBeenCalled();
		expect(mocks.relaunch).not.toHaveBeenCalled();
		await vi.waitFor(() => expect(updateNoticeSnapshot().notices).toEqual([]));
		expect(beta.close).toHaveBeenCalledOnce();
	});

	it("does not offer a Beta version a check found after Beta was turned off", async () => {
		const pending = deferred<ReturnType<typeof release>>();
		const late = release("1.0.3");
		mocks.check.mockReturnValueOnce(pending.promise).mockRejectedValueOnce(new Error("HTTP 503"));
		const first = checkForAppUpdates();
		chooseBeta(false);
		const second = checkForAppUpdates();
		pending.resolve(late);
		await first;
		expect(await second).toBe("error");
		expect(late.close).toHaveBeenCalledOnce();
		expect(updateNoticeSnapshot().notices).toEqual([]);
	});

	it("checks the newly chosen feed once the check of the other one settled", async () => {
		const pending = deferred<null>();
		mocks.check.mockReturnValueOnce(pending.promise).mockResolvedValueOnce(release("1.0.1"));
		const first = checkForAppUpdates();
		chooseBeta(false);
		const second = checkForAppUpdates();
		await vi.waitFor(() => expect(mocks.check.mock.calls).toEqual([[true]]));
		pending.resolve(null);
		// The Beta answer no longer says anything about the chosen feed.
		expect(await first).toBe("idle");
		expect(await second).toBe("available");
		expect(mocks.check.mock.calls).toEqual([[true], [false]]);
		expect(offeredVersion()).toBe(JSON.stringify(["1.0.0", "1.0.1"]));
	});
});

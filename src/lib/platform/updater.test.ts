import { afterEach, describe, expect, it, vi } from "vitest";
import {
	APP_UPDATE_SOURCE_REF,
	appUpdateCheckSnapshot,
	checkForAppUpdates,
	startUpdateChecks,
	subscribeAppUpdateChecks,
} from "@/lib/platform/updater";
import {
	performUpdateNoticeAction,
	resetUpdateNotices,
	updateNoticeSnapshot,
} from "@/lib/updates/updateNotice";

const mocks = vi.hoisted(() => ({ check: vi.fn(), relaunch: vi.fn() }));
vi.mock("@tauri-apps/plugin-updater", () => ({ check: mocks.check }));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: mocks.relaunch }));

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
	return { currentVersion: "1.0.0", version, download, close: vi.fn().mockResolvedValue(undefined) };
}

/** Serve `version` from the feed. Like the plugin, every check returns a new
 * resource; the first one is the resource the notice keeps. */
function publish(version: string, download?: Parameters<typeof release>[1]) {
	const offered = release(version, download);
	mocks.check.mockResolvedValueOnce(offered).mockImplementation(async () => release(version));
	return offered;
}

afterEach(() => {
	resetUpdateNotices();
	vi.resetAllMocks();
	vi.useRealTimers();
	vi.unstubAllEnvs();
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

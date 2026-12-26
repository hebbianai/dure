import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { resolveText, setLang } from "@/lib/i18n";
import type { AppUpdateDownloadEvent } from "@/lib/ipc/appUpdateFeed";
import {
	checkForAppUpdates,
	APP_UPDATE_SOURCE_REF,
} from "@/lib/platform/updater";
import {
	closeUpdateCard,
	performUpdateNoticeAction,
	resetUpdateNotices,
	subscribeUpdateNotices,
	updateNoticeSnapshot,
} from "@/lib/updates/updateNotice";
import { RESTART_WOULD_INTERRUPT } from "@/lib/workspace/window/appRestartProtocol";

const mocks = vi.hoisted(() => ({
	check: vi.fn(),
	relaunch: vi.fn(),
	prepare: vi.fn(),
}));
// The app reads its feed through the Tauri adapter (#2865).
vi.mock("@/lib/ipc/appUpdateFeed", async (original) => ({
	...(await original<typeof import("@/lib/ipc/appUpdateFeed")>()),
	checkAppUpdateFeed: mocks.check,
}));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: mocks.relaunch }));
vi.mock("@/lib/workspace/window/appRestart", () => ({
	withPreparedAppRestart: mocks.prepare,
}));

beforeEach(() => {
	setLang("en");
	mocks.check.mockReset();
	mocks.prepare
		.mockReset()
		.mockImplementation(
			async (commit: (verify: () => Promise<void>) => Promise<void>) =>
				commit(async () => {}),
		);
	mocks.relaunch.mockReset().mockResolvedValue(undefined);
});
afterEach(() => {
	resetUpdateNotices();
	vi.clearAllMocks();
	setLang("ko");
});

function release(version: string) {
	return {
		currentVersion: "0.2.4",
		version,
		download: vi
			.fn<(event?: (event: AppUpdateDownloadEvent) => void) => Promise<void>>()
			.mockResolvedValue(undefined),
		cancelDownload: vi.fn().mockResolvedValue(undefined),
		install: vi.fn().mockResolvedValue(undefined),
		close: vi.fn().mockResolvedValue(undefined),
	};
}

/** Serve `version` from the feed. Like the plugin, every check returns a new
 * resource; the first one is the resource the notice keeps. */
function publish(version: string) {
	const offered = release(version);
	mocks.check
		.mockResolvedValueOnce(offered)
		.mockImplementation(async () => release(version));
	return offered;
}

const resource = () => publish("0.2.5");

/** The person is writing when the next restart is prepared, so the downloaded
 * update waits for them. */
const personWrites = () =>
	mocks.prepare.mockRejectedValueOnce(new Error(RESTART_WOULD_INTERRUPT));

/** The download progress as the card draws it. */
function drawnProgress() {
	const progress = updateNoticeSnapshot().notices[0].progress;
	return progress && { ...progress, label: resolveText(progress.label) };
}

function deferred() {
	let resolve!: () => void;
	const promise = new Promise<void>((done) => {
		resolve = done;
	});
	return { promise, resolve };
}

describe("user-owned update stages", () => {
	it("coalesces chunk progress without inventing bytes or a timer", async () => {
		const update = resource();
		update.download.mockImplementationOnce(async (event) => {
			event?.({ event: "Started", data: { contentLength: 1000 } });
			for (let index = 0; index < 1000; index++)
				event?.({ event: "Progress", data: { chunkLength: 1 } });
			expect(drawnProgress()).toEqual({
				label: "1000B of 1000B downloaded",
				percent: 100,
			});
		});
		await checkForAppUpdates();
		const changed = vi.fn();
		const stop = subscribeUpdateNotices(changed);
		try {
			await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
			expect(changed.mock.calls.length).toBeLessThan(110);
			// A failed expectation inside download() would surface as a failed download.
			expect(updateNoticeSnapshot().notices[0]?.phase).toBe("ready");
		} finally {
			stop();
		}
	});
	it("downloads, installs and restarts on one press, and does nothing before it (#4105)", async () => {
		const update = resource();
		await checkForAppUpdates();
		expect(update.download).not.toHaveBeenCalled();
		expect(updateNoticeSnapshot().notices[0]).toMatchObject({
			impact: { key: "platform.updater.installImpact" },
			primaryAction: { label: { key: "platform.updater.installRestart" } },
		});
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(update.download).toHaveBeenCalledOnce();
		expect(mocks.prepare).toHaveBeenCalledExactlyOnceWith(
			expect.any(Function),
			true,
		);
		expect(update.install).toHaveBeenCalledOnce();
		expect(mocks.relaunch).toHaveBeenCalledOnce();
	});

	it("waits, ready, for one press on Restart when the person is writing (#4105)", async () => {
		const update = resource();
		personWrites();
		await checkForAppUpdates();
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(update.install).not.toHaveBeenCalled();
		expect(mocks.relaunch).not.toHaveBeenCalled();
		const [waiting] = updateNoticeSnapshot().notices;
		expect(waiting).toMatchObject({
			phase: "ready",
			title: { key: "platform.updater.readyToRestart" },
			impact: { key: "platform.updater.restartImpact" },
			primaryAction: { label: { key: "platform.updater.restart" } },
		});
		expect(waiting.error).toBeUndefined();
		// Their own press restarts whatever they are writing.
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(mocks.prepare).toHaveBeenLastCalledWith(expect.any(Function), false);
		expect(update.download).toHaveBeenCalledOnce();
		expect(update.install).toHaveBeenCalledOnce();
		expect(mocks.relaunch).toHaveBeenCalledOnce();
	});

	it("offers the update again, without an error, after a cancelled download (#4105)", async () => {
		const update = resource();
		let stopped!: (reason: Error) => void;
		update.download.mockReturnValueOnce(
			new Promise((_, reject) => {
				stopped = reject;
			}),
		);
		update.cancelDownload.mockImplementationOnce(async () =>
			stopped(new Error("app_update_cancelled")),
		);
		await checkForAppUpdates();
		expect(updateNoticeSnapshot().notices[0].cancel).toBeUndefined();
		const action = performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		await vi.waitFor(() => expect(update.download).toHaveBeenCalledOnce());
		updateNoticeSnapshot().notices[0].cancel?.();
		await action;
		const [offered] = updateNoticeSnapshot().notices;
		expect(offered).toMatchObject({
			phase: "ready",
			title: { key: "platform.updater.updateAvailable" },
			primaryAction: { label: { key: "platform.updater.installRestart" } },
		});
		expect(offered.error).toBeUndefined();
		expect(offered.progress).toBeUndefined();
		expect(offered.cancel).toBeUndefined();
		expect(mocks.prepare).not.toHaveBeenCalled();
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(update.download).toHaveBeenCalledTimes(2);
		expect(mocks.relaunch).toHaveBeenCalledOnce();
	});

	it("never restarts when the person cancelled just as the download ended (#4105)", async () => {
		const update = resource();
		update.download.mockImplementationOnce(async () => {
			updateNoticeSnapshot().notices[0].cancel?.();
		});
		await checkForAppUpdates();
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(update.cancelDownload).toHaveBeenCalledOnce();
		expect(mocks.prepare).not.toHaveBeenCalled();
		expect(updateNoticeSnapshot().notices[0]).toMatchObject({
			phase: "ready",
			primaryAction: { label: { key: "platform.updater.installRestart" } },
		});
	});

	it("projects actual byte progress, stays indeterminate for missing lengths and waits for signature verification", async () => {
		personWrites();
		const update = resource();
		let event!: (event: AppUpdateDownloadEvent) => void;
		let finish!: () => void;
		update.download.mockImplementationOnce((onEvent) => {
			event = onEvent!;
			return new Promise((resolve) => {
				finish = resolve;
			});
		});
		await checkForAppUpdates();
		const action = performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		await vi.waitFor(() => expect(update.download).toHaveBeenCalledOnce());
		try {
			event({ event: "Started", data: {} });
			event({ event: "Progress", data: { chunkLength: 512 } });
			expect(drawnProgress()).toEqual({
				label: "512B downloaded",
			});
			event({ event: "Started", data: { contentLength: 1024 } });
			event({ event: "Progress", data: { chunkLength: 512 } });
			expect(drawnProgress()).toEqual({
				label: "512B of 1KB downloaded",
				percent: 50,
			});
			event({ event: "Finished" });
			expect(updateNoticeSnapshot().notices[0]).toMatchObject({
				phase: "running",
				progress: { label: { key: "platform.updater.verifying" } },
			});
			expect(update.install).not.toHaveBeenCalled();
		} finally {
			finish();
			await action;
		}
		expect(updateNoticeSnapshot().notices[0]).toMatchObject({
			phase: "ready",
			primaryAction: { label: { key: "platform.updater.restart" } },
		});
		expect(updateNoticeSnapshot().notices[0].progress).toBeUndefined();
	});

	it("does not offer installation when the transport finished but signature verification failed", async () => {
		const update = resource();
		update.download.mockImplementationOnce(async (event) => {
			event?.({ event: "Finished" });
			throw new Error("invalid signature.");
		});
		await checkForAppUpdates();
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(updateNoticeSnapshot().notices[0]).toMatchObject({
			phase: "failed",
			primaryAction: { label: { key: "platform.updater.installRestart" } },
			error: {
				key: "platform.updater.downloadFailed",
				vars: { error: "invalid signature" },
			},
		});
		expect(update.install).not.toHaveBeenCalled();
		expect(mocks.prepare).not.toHaveBeenCalled();
	});

	it.each([null, "0.2.5"])(
		"retains the verified download when the feed answers %s or the card is closed",
		async (version) => {
			personWrites();
			const update = resource();
			await checkForAppUpdates();
			await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
			closeUpdateCard();
			const answer = version ? release(version) : null;
			mocks.check.mockResolvedValueOnce(answer);
			expect(await checkForAppUpdates()).toBe("available");
			if (answer) expect(answer.close).toHaveBeenCalledOnce();
			expect(update.close).not.toHaveBeenCalled();
			expect(mocks.relaunch).not.toHaveBeenCalled();
			expect(updateNoticeSnapshot().notices[0]).toMatchObject({
				details: "0.2.4 → 0.2.5",
				primaryAction: { label: { key: "platform.updater.restart" } },
			});
		},
	);

	it("retries a refused install using the verified bytes without downloading again", async () => {
		personWrites();
		const update = resource();
		await checkForAppUpdates();
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		update.install.mockRejectedValueOnce(new Error("permission denied"));
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(mocks.relaunch).not.toHaveBeenCalled();
		expect(updateNoticeSnapshot().notices[0]).toMatchObject({
			phase: "failed",
			error: {
				key: "platform.updater.installFailed",
				vars: { error: "permission denied" },
			},
		});
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(update.download).toHaveBeenCalledOnce();
		expect(update.install).toHaveBeenCalledTimes(2);
		expect(mocks.relaunch).toHaveBeenCalledOnce();
	});

	it("preserves downloaded bytes when preparation fails, then installs once after successful preparation", async () => {
		personWrites();
		const update = resource();
		await checkForAppUpdates();
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		mocks.prepare.mockRejectedValueOnce(
			new Error("secondary window disk full"),
		);
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(update.install).not.toHaveBeenCalled();
		expect(mocks.relaunch).not.toHaveBeenCalled();
		expect(updateNoticeSnapshot().notices[0]).toMatchObject({
			phase: "failed",
			primaryAction: { label: { key: "platform.updater.restart" } },
		});
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(update.download).toHaveBeenCalledOnce();
		expect(update.install).toHaveBeenCalledOnce();
		expect(mocks.relaunch).toHaveBeenCalledOnce();
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(mocks.relaunch).toHaveBeenCalledOnce();
	});

	it("retries restart without reinstalling after installation succeeded but relaunch failed", async () => {
		personWrites();
		const update = resource();
		await checkForAppUpdates();
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		mocks.relaunch.mockRejectedValueOnce(new Error("restart refused"));
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(updateNoticeSnapshot().notices[0]).toMatchObject({
			phase: "failed",
			primaryAction: { label: { key: "platform.updater.restart" } },
		});
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(update.download).toHaveBeenCalledOnce();
		expect(update.install).toHaveBeenCalledOnce();
		expect(mocks.relaunch).toHaveBeenCalledTimes(2);
	});

	it("does not reinstall when final window verification refuses the restart", async () => {
		personWrites();
		const update = resource();
		await checkForAppUpdates();
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		mocks.prepare.mockImplementationOnce(async (commit) =>
			commit(async () => {
				throw new Error("window changed");
			}),
		);
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(update.install).toHaveBeenCalledOnce();
		expect(mocks.relaunch).not.toHaveBeenCalled();
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(update.install).toHaveBeenCalledOnce();
		expect(mocks.relaunch).toHaveBeenCalledOnce();
	});
});

describe("the newest published release", () => {
	it("downloads a release published after the notice instead of the one it offered", async () => {
		personWrites();
		const offered = resource();
		await checkForAppUpdates();
		const newest = publish("0.2.7");
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(offered.download).not.toHaveBeenCalled();
		expect(offered.close).toHaveBeenCalledOnce();
		expect(newest.download).toHaveBeenCalledOnce();
		expect(updateNoticeSnapshot().notices[0]).toMatchObject({
			revision: JSON.stringify(["0.2.4", "0.2.7"]),
			description: {
				key: "platform.updater.versionReady",
				vars: { version: "0.2.7" },
			},
			details: "0.2.4 → 0.2.7",
			phase: "ready",
			primaryAction: { label: { key: "platform.updater.restart" } },
		});
	});

	it("downloads the newest release instead of installing superseded bytes", async () => {
		personWrites();
		personWrites();
		const offered = resource();
		await checkForAppUpdates();
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		const newest = publish("0.2.7");
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(offered.install).not.toHaveBeenCalled();
		expect(offered.close).toHaveBeenCalledOnce();
		expect(newest.download).toHaveBeenCalledOnce();
		// Once for each download, and refused both times.
		expect(mocks.prepare).toHaveBeenCalledTimes(2);
		expect(mocks.relaunch).not.toHaveBeenCalled();
		expect(updateNoticeSnapshot().notices[0]).toMatchObject({
			details: "0.2.4 → 0.2.7",
			phase: "ready",
			primaryAction: { label: { key: "platform.updater.restart" } },
		});
	});

	it("replaces a downloaded update that a scheduled check finds superseded and releases it", async () => {
		personWrites();
		const offered = resource();
		await checkForAppUpdates();
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		const newest = publish("0.2.7");
		expect(await checkForAppUpdates()).toBe("available");
		expect(offered.close).toHaveBeenCalledOnce();
		expect(newest.download).not.toHaveBeenCalled();
		expect(updateNoticeSnapshot().notices[0]).toMatchObject({
			details: "0.2.4 → 0.2.7",
			phase: "ready",
			primaryAction: { label: { key: "platform.updater.installRestart" } },
		});
	});

	it("never moves an offer back to an older release from a stale feed", async () => {
		const newest = publish("0.2.7");
		await checkForAppUpdates();
		const stale = publish("0.2.5");
		expect(await checkForAppUpdates()).toBe("available");
		expect(stale.close).toHaveBeenCalledOnce();
		expect(newest.close).not.toHaveBeenCalled();
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(stale.download).not.toHaveBeenCalled();
		expect(newest.download).toHaveBeenCalledOnce();
	});

	it("proceeds with the chosen release when the re-check fails", async () => {
		personWrites();
		const offered = resource();
		await checkForAppUpdates();
		mocks.check.mockRejectedValueOnce(new Error("offline"));
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		expect(offered.download).toHaveBeenCalledOnce();
		expect(updateNoticeSnapshot().notices[0]).toMatchObject({
			phase: "ready",
			primaryAction: { label: { key: "platform.updater.restart" } },
		});
	});

	it("acts on the chosen release when the re-check stalls, and the late answer never interrupts it", async () => {
		personWrites();
		vi.useFakeTimers();
		try {
			const offered = resource();
			await checkForAppUpdates();
			let answer!: (update: unknown) => void;
			mocks.check.mockReturnValueOnce(
				new Promise((resolve) => {
					answer = resolve;
				}),
			);
			const downloading = deferred();
			offered.download.mockReturnValueOnce(downloading.promise);
			const action = performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
			await vi.advanceTimersByTimeAsync(14_999);
			expect(offered.download).not.toHaveBeenCalled();
			await vi.advanceTimersByTimeAsync(1);
			expect(offered.download).toHaveBeenCalledOnce();
			const late = release("0.2.7");
			answer(late);
			await vi.waitFor(() => expect(late.close).toHaveBeenCalledOnce());
			downloading.resolve();
			await action;
			expect(offered.close).not.toHaveBeenCalled();
			expect(updateNoticeSnapshot().notices[0]).toMatchObject({
				details: "0.2.4 → 0.2.5",
				primaryAction: { label: { key: "platform.updater.restart" } },
			});
		} finally {
			vi.useRealTimers();
		}
	});

	it("never interrupts an install in progress", async () => {
		personWrites();
		const offered = resource();
		await checkForAppUpdates();
		await performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		const installing = deferred();
		offered.install.mockReturnValueOnce(installing.promise);
		const action = performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
		await vi.waitFor(() => expect(offered.install).toHaveBeenCalledOnce());
		const newest = publish("0.2.7");
		const checksBefore = mocks.check.mock.calls.length;
		try {
			expect(await checkForAppUpdates()).toBe("available");
			expect(mocks.check).toHaveBeenCalledTimes(checksBefore);
			expect(updateNoticeSnapshot().notices[0]).toMatchObject({
				details: "0.2.4 → 0.2.5",
				phase: "running",
			});
		} finally {
			installing.resolve();
			await action;
		}
		expect(offered.close).not.toHaveBeenCalled();
		expect(newest.download).not.toHaveBeenCalled();
		expect(mocks.relaunch).toHaveBeenCalledOnce();
	});
});

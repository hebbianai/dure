import { afterEach, describe, expect, it, vi } from "vitest";
import {
	checkAppUpdateFeed,
	getsBetaVersions,
} from "@/lib/ipc/appUpdateFeed";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", async (original) => ({
	...(await original<typeof import("@tauri-apps/api/core")>()),
	invoke: mocks.invoke,
}));

afterEach(() => {
	vi.resetAllMocks();
});

describe("the app's update feed (#2865)", () => {
	it("is Beta unless the person turned Beta off", () => {
		expect(getsBetaVersions({})).toBe(true);
		expect(getsBetaVersions({ appUpdateBeta: true })).toBe(true);
		expect(getsBetaVersions({ appUpdateBeta: false })).toBe(false);
	});

	it("asks the adapter for the chosen feed and wraps its offer", async () => {
		mocks.invoke.mockResolvedValueOnce({
			rid: 7,
			currentVersion: "0.2.160",
			version: "0.2.161",
			body: "Notes",
		});
		const update = await checkAppUpdateFeed(false);
		expect(mocks.invoke).toHaveBeenCalledWith("app_update_check", {
			beta: false,
		});
		expect(update).toMatchObject({
			rid: 7,
			currentVersion: "0.2.160",
			version: "0.2.161",
			body: "Notes",
		});
	});

	it("downloads, cancels and installs the release it was offered (#4105)", async () => {
		mocks.invoke.mockResolvedValueOnce({
			rid: 7,
			currentVersion: "0.2.160",
			version: "0.2.161",
		});
		const update = await checkAppUpdateFeed(true);
		mocks.invoke.mockReset().mockResolvedValue(undefined);
		vi.stubGlobal("window", {
			// `close()` is Tauri's own, which asks the bridge itself.
			__TAURI_INTERNALS__: { transformCallback: () => 1, invoke: mocks.invoke },
		});
		await update?.download(vi.fn());
		await update?.cancelDownload();
		await update?.install();
		await update?.close();
		vi.unstubAllGlobals();
		expect(mocks.invoke.mock.calls.map((call) => call.slice(0, 2))).toEqual([
			["app_update_download", { rid: 7, onEvent: expect.anything() }],
			["app_update_cancel", { rid: 7 }],
			["app_update_install", { rid: 7 }],
			["plugin:resources|close", { rid: 7 }],
		]);
	});

	it("is null when the feed has nothing newer", async () => {
		mocks.invoke.mockResolvedValueOnce(null);
		expect(await checkAppUpdateFeed(true)).toBeNull();
		expect(mocks.invoke).toHaveBeenCalledWith("app_update_check", {
			beta: true,
		});
	});
});

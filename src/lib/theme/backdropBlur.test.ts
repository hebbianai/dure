// @vitest-environment jsdom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { markMissingBackdropBlur } from "@/lib/theme/backdropBlur";

const { draws, isTauri, platform } = vi.hoisted(() => ({
	draws: vi.fn<() => Promise<boolean>>(),
	isTauri: vi.fn(() => true),
	platform: vi.fn(() => "linux"),
}));
vi.mock("@/lib/ipc/core", () => ({ isTauri }));
vi.mock("@/lib/ipc/system", () => ({ webviewDrawsBackdropBlur: draws }));
vi.mock("@/lib/workspace/desktop/desktopPlatform", () => ({
	detectDesktopPlatform: platform,
}));

const mark = () => document.documentElement.dataset.backdropBlur;

describe("markMissingBackdropBlur", () => {
	beforeEach(() => {
		isTauri.mockReturnValue(true);
		platform.mockReturnValue("linux");
	});
	afterEach(() => {
		draws.mockReset();
		delete document.documentElement.dataset.backdropBlur;
	});

	it("marks a page whose WebView draws no blur", async () => {
		draws.mockResolvedValue(false);
		await markMissingBackdropBlur();
		expect(mark()).toBe("none");
	});

	it("takes the mark off once the WebView says it draws the blur", async () => {
		let answer = (_drawn: boolean) => {};
		draws.mockReturnValue(new Promise((resolve) => (answer = resolve)));
		const marked = markMissingBackdropBlur();
		expect(mark()).toBe("none");
		answer(true);
		await marked;
		expect(mark()).toBeUndefined();
	});

	it("keeps the mark when the window can't answer", async () => {
		draws.mockRejectedValue(new Error("no such command"));
		await markMissingBackdropBlur();
		expect(mark()).toBe("none");
	});

	it.each([
		["macOS", true, "macos"],
		["Windows", true, "windows"],
		["a browser", false, "linux"],
	])("leaves %s as it is, without asking", async (_name, tauri, os) => {
		isTauri.mockReturnValue(tauri);
		platform.mockReturnValue(os);
		await markMissingBackdropBlur();
		expect(mark()).toBeUndefined();
		expect(draws).not.toHaveBeenCalled();
	});
});

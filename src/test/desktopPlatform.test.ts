// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import { setDesktopPlatform } from "@/test/desktopPlatform";

describe("the desktop a test runs on", () => {
	it("is Linux, whatever machine runs the test", () => {
		expect(navigator.platform).toBe("Linux x86_64");
		expect(detectDesktopPlatform()).toBe("linux");
	});

	it.each(["linux", "macos", "windows"] as const)("is %s once a test asks for it", (desktop) => {
		setDesktopPlatform(desktop);
		expect(detectDesktopPlatform()).toBe(desktop);
		// Only the OS changes: the user agent still says this is jsdom.
		expect(navigator.userAgent).toMatch(/^Mozilla\/5\.0 \([^()]+\) .* jsdom\//);
	});

	it("is Linux again in the test after one that asked for another", () => {
		expect(detectDesktopPlatform()).toBe("linux");
	});
});

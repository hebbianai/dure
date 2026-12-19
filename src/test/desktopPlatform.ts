import type { DesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";

type Desktop = Exclude<DesktopPlatform, "unknown">;

/** How each desktop's WebView names the machine in `navigator`. */
const IDENTITIES: Record<Desktop, { platform: string; system: string }> = {
	linux: { platform: "Linux x86_64", system: "X11; Linux x86_64" },
	macos: { platform: "MacIntel", system: "Macintosh; Intel Mac OS X 10_15_7" },
	windows: { platform: "Win32", system: "Windows NT 10.0; Win64; x64" },
};

/**
 * Makes `navigator` report one desktop for the rest of the test. The setup
 * (src/test/setup.ts) starts every test on Linux. A module that reads the
 * platform as it loads needs this in `vi.hoisted`, or before a fresh import.
 */
export function setDesktopPlatform(desktop: Desktop) {
	const { platform, system } = IDENTITIES[desktop];
	// jsdom names the OS in the first parentheses; Node's user agent has none.
	const userAgent = navigator.userAgent.replace(/\([^)]*\)/, `(${system})`);
	for (const [name, value] of Object.entries({ platform, userAgent }))
		Object.defineProperty(navigator, name, {
			configurable: true,
			get: () => value,
		});
}

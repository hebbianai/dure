import {
	type DesktopPlatform,
	detectDesktopPlatform,
} from "@/lib/workspace/desktop/desktopPlatform";
import { PROVIDERS, type Provider } from "@/types";

/** Whether a provider that has accounts elsewhere keeps to its own login on
 * this computer. On Windows only some can have further accounts yet. */
export function keepsToSystemLogin(
	provider: Provider,
	platform: DesktopPlatform = detectDesktopPlatform(),
): boolean {
	const { configEnv, accountsOnWindows } = PROVIDERS[provider];
	return (
		platform === "windows" && configEnv !== undefined && !accountsOnWindows
	);
}

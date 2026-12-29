import {
	type DesktopPlatform,
	detectDesktopPlatform,
} from "@/lib/workspace/desktop/desktopPlatform";
import { PROVIDERS, type Provider } from "@/types";

/** Whether a provider that has accounts elsewhere keeps to its own login on
 * this computer. On Windows the backend can't check yet that only the person
 * reads a further account's login. */
export function keepsToSystemLogin(
	provider: Provider,
	platform: DesktopPlatform = detectDesktopPlatform(),
): boolean {
	return platform === "windows" && PROVIDERS[provider].configEnv !== undefined;
}

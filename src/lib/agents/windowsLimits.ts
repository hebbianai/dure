import { t } from "@/lib/i18n";
import {
	type DesktopPlatform,
	detectDesktopPlatform,
} from "@/lib/workspace/desktop/desktopPlatform";
import { PROVIDERS, type Provider } from "@/types";

/** Providers Dure's backend can't start on Windows yet: Codex serves its
 * connection on a Unix socket. */
const NOT_ON_WINDOWS: ReadonlySet<Provider> = new Set(["codex"]);

/** Why an agent of `provider` can't start on this computer, if it can't. One
 * on a server or in a cloud has no such limit. */
export function cannotRunHere(
	provider: Provider,
	place: { readonly hostId: string | null; readonly cloud?: unknown },
	platform: DesktopPlatform = detectDesktopPlatform(),
): string | undefined {
	if (platform !== "windows" || place.hostId || place.cloud) return;
	if (!NOT_ON_WINDOWS.has(provider)) return;
	return t("agents.startFailure.notOnWindows", { label: PROVIDERS[provider].label });
}

/** Whether a provider that has accounts elsewhere keeps to its own login on
 * this computer. On Windows the backend can't check yet that only the person
 * reads a further account's login. */
export function keepsToSystemLogin(
	provider: Provider,
	platform: DesktopPlatform = detectDesktopPlatform(),
): boolean {
	return platform === "windows" && PROVIDERS[provider].configEnv !== undefined;
}

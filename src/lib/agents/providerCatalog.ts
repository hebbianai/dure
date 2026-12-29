import {
	ACTIVE_PROVIDER_IDS,
	PROVIDER_IDS,
	PROVIDERS,
} from "../../../cli/lib/contracts/provider-catalog.mjs";
import {
	type DesktopPlatform,
	detectDesktopPlatform,
} from "@/lib/workspace/desktop/desktopPlatform";
import type { InterfaceMode } from "@/lib/workspace/pane/interfaceMode";

export { ACTIVE_PROVIDER_IDS, PROVIDERS, PROVIDER_IDS };
export {
	isActiveProvider,
	isShutdownProvider,
	providerShutdown,
	scheduledShutdownProvider,
} from "../../../cli/lib/contracts/provider-catalog.mjs";

/** Providers whose turn end reaches Dure only through the lifecycle plugin
 * that Dure's POSIX launcher installs. On Windows they would never leave
 * "working", so Basic doesn't offer them there; Pro still does. */
const BASIC_NEEDS_POSIX_LAUNCHER: ReadonlySet<string> = new Set(["antigravity"]);

/** Rollout visibility is independent of installation and runtime capabilities. */
export function providersForInterfaceMode(
	mode: InterfaceMode,
	platform: DesktopPlatform = detectDesktopPlatform(),
) {
	return ACTIVE_PROVIDER_IDS.filter(
		(id) =>
			mode === "pro" ||
			(PROVIDERS[id].basic === true &&
				!(platform === "windows" && BASIC_NEEDS_POSIX_LAUNCHER.has(id))),
	);
}

/** The name a program's own status report reads by: the provider whose
 * program sends that `app` token, else the token itself. */
export function programStatusAppLabel(app: string): string {
	return (
		PROVIDER_IDS.map((id) => PROVIDERS[id]).find(
			(provider) => provider.programStatusApp === app,
		)?.label ?? app
	);
}

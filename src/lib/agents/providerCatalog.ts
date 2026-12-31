import {
	ACTIVE_PROVIDER_IDS,
	PROVIDER_IDS,
	PROVIDERS,
} from "../../../cli/lib/contracts/provider-catalog.mjs";
import {
	type DesktopPlatform,
	detectDesktopPlatform,
} from "@/lib/workspace/desktop/desktopPlatform";
import type { Provider } from "../../../cli/lib/contracts/provider-catalog.mjs";

export { ACTIVE_PROVIDER_IDS, PROVIDERS, PROVIDER_IDS };
export {
	isActiveProvider,
	isShutdownProvider,
	providerShutdown,
	scheduledShutdownProvider,
} from "../../../cli/lib/contracts/provider-catalog.mjs";

/** Preserve catalog order within each group, regardless of probe order. */
export function orderedProviders(installed: readonly Provider[]): Provider[] {
	const rank = (id: Provider) =>
		PROVIDERS[id].featured ? 0 : installed.includes(id) ? 1 : 2;
	return [...ACTIVE_PROVIDER_IDS].sort((a, b) => rank(a) - rank(b));
}

/** The desktop's platform says nothing about a remote launcher. */
export function launchPlatform(remote: boolean): DesktopPlatform {
	return remote ? "unknown" : detectDesktopPlatform();
}

export function canLaunchProvider(
	provider: Provider,
	platform: DesktopPlatform | undefined,
) {
	return (
		platform !== "windows" || !PROVIDERS[provider].turnEndRequiresPosixPlugin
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

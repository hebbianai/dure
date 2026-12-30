import { isActiveProvider } from "@/lib/agents/providerCatalog";
import type { Provider } from "@/types";

/** The one place a "default agent" preference is turned into a provider.
 *
 * `preferred` is the stored `uiPrefs.defaultProvider` (undefined = Auto).
 * A persisted preference can outlive an uninstall or a catalog change, so it
 * is honored only while it is still in `available` (featured or installed);
 * otherwise Auto wins. When `installed` providers are known and non-empty,
 * Auto prefers the first available provider that is installed before falling
 * back to uninstalled featured providers. Both new-agent surfaces call this rather
 * than carrying their own literal fallback. */
export function resolveDefaultProvider(
	preferred: Provider | undefined,
	candidates: readonly Provider[],
	installed?: readonly Provider[],
): Provider {
	const available = candidates.filter(isActiveProvider);
	if (preferred !== undefined && available.includes(preferred)) return preferred;
	if (installed && installed.length > 0) {
		const present = new Set(installed);
		const firstInstalled = available.find((provider) => present.has(provider));
		if (firstInstalled !== undefined) return firstInstalled;
	}
	const first = available[0];
	if (first === undefined) throw new Error("no provider is available");
	return first;
}

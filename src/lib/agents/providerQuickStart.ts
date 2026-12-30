import { orderedProviders } from "@/lib/agents/providerCatalog";
import type { Provider } from "@/types";

/** Buttons use the same order as New, restricted to the launcher's choices. */
export function quickStartProviders(
	candidates: readonly Provider[],
	installed: readonly Provider[],
	limit: number,
): Provider[] {
	if (limit <= 0) return [];
	const available = new Set(candidates);
	return orderedProviders(installed).filter(id => available.has(id)).slice(0, limit);
}

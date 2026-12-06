import { useRef, useState } from "react";
import type { ObservedProviderCatalogV1 } from "@/lib/agents/providerModels";
import type { ProviderCatalogSource } from "@/lib/agents/providerModelCatalogSource";

/** Discovery is an explicit menu action, never a pane-mount side effect. */
export function useProviderCatalog(source?: ProviderCatalogSource) {
	const [snapshot, setSnapshot] = useState<{
		key: string;
		catalog?: ObservedProviderCatalogV1;
		loading: boolean;
		error: boolean;
	}>();
	const request = useRef(0);
	const inFlight = useRef<{
		key: string;
		promise: Promise<ObservedProviderCatalogV1 | undefined>;
	}>(undefined);
	const current = snapshot?.key === source?.key ? snapshot : undefined;
	const refresh = async () => {
		if (!source) return;
		if (inFlight.current?.key === source.key) return inFlight.current.promise;
		const sequence = ++request.current;
		setSnapshot({
			key: source.key,
			catalog: current?.catalog,
			loading: true,
			error: false,
		});
		const pending = (async () => {
			try {
				const catalog = await source.load();
				if (sequence === request.current)
					setSnapshot({ key: source.key, catalog, loading: false, error: false });
				return catalog;
			} catch {
				if (sequence === request.current)
					setSnapshot({ key: source.key, loading: false, error: true });
			}
		})();
		inFlight.current = { key: source.key, promise: pending };
		void pending.then(() => {
			if (inFlight.current?.promise === pending) inFlight.current = undefined;
		});
		return pending;
	};
	return {
		refresh,
		catalog: current?.catalog,
		loading: current?.loading ?? false,
		error: current?.error ?? false,
		onOpenChange: (open: boolean) => {
			if (open) void refresh();
		},
	};
}

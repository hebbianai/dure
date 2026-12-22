import { lazy, Suspense, useCallback, useEffect } from "react";
import { LazyOverlayFallback } from "@/components/common/LazyOverlayFallback";
import { onOpenNativeSearch } from "@/lib/search/nativeSearchBus";
import { useCatalogShortcuts } from "@/lib/settings/catalogShortcuts";
import { useOverlayActivation } from "@/lib/ui/overlayActivation";

const NativeSearchDialog = lazy(() =>
	import("@/components/search/NativeSearchDialog").then((module) => ({
		default: module.NativeSearchDialog,
	})),
);

/** Keep the native-search catalog and source adapters out of cold startup.
 * This tiny launcher owns every activation path so an event cannot disappear
 * while the dialog chunk is still loading. */
export function LazyNativeSearchDialog() {
	const { activation: request, open } = useOverlayActivation<{
		initialQuery: string;
		restoreMessageSearch?: boolean;
	}>();
	const activate = useCallback(
		(
			initialQuery: string,
			options?: { readonly restoreMessageSearch?: boolean },
		) =>
			open({
				initialQuery,
				...(options?.restoreMessageSearch
					? { restoreMessageSearch: true }
					: {}),
			}),
		[open],
	);

	useEffect(() => onOpenNativeSearch(activate), [activate]);
	useCatalogShortcuts("capture", [
		{ id: "native-search", yieldTo: ["terminal-first"], run: () => activate("") },
	]);

	if (!request) return null;
	return (
		<Suspense fallback={<LazyOverlayFallback />}>
			<NativeSearchDialog request={request} />
		</Suspense>
	);
}

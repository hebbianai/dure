const OPEN_NATIVE_SEARCH_EVENT = "dure:open-native-search";

interface OpenNativeSearchDetail {
	readonly initialQuery?: string;
	readonly restoreMessageSearch?: boolean;
}

export function openNativeSearch(
	initialQuery = "",
	options?: { readonly restoreMessageSearch?: boolean },
): void {
	window.dispatchEvent(
		new CustomEvent<OpenNativeSearchDetail>(OPEN_NATIVE_SEARCH_EVENT, {
			detail: {
				initialQuery,
				...(options?.restoreMessageSearch
					? { restoreMessageSearch: true }
					: {}),
			},
		}),
	);
}

export function onOpenNativeSearch(
	callback: (
		initialQuery: string,
		options?: { readonly restoreMessageSearch?: boolean },
	) => void,
): () => void {
	const handler = (event: Event) => {
		const detail = (event as CustomEvent<OpenNativeSearchDetail>).detail;
		callback(
			typeof detail?.initialQuery === "string" ? detail.initialQuery : "",
			detail?.restoreMessageSearch ? { restoreMessageSearch: true } : undefined,
		);
	};
	window.addEventListener(OPEN_NATIVE_SEARCH_EVENT, handler);
	return () => window.removeEventListener(OPEN_NATIVE_SEARCH_EVENT, handler);
}

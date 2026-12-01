import { t } from "@/lib/i18n";

/** What a lazily loaded overlay shows while its chunk loads, where the
 * overlay itself will open. */
export function LazyOverlayFallback() {
	return (
		<div
			role="status"
			className="fixed inset-0 z-50 flex items-start justify-center pt-[18vh] text-xs text-muted-foreground"
		>
			{t("common.loading")}
		</div>
	);
}

import {
	type BrowserMediaObservation,
	browserMediaNotice,
} from "@/lib/browser/browserMedia";
import { t } from "@/lib/i18n";

export function BrowserMediaNotice({
	media,
}: {
	media?: BrowserMediaObservation;
}) {
	const notice = browserMediaNotice(media);
	if (!notice) return null;
	return (
		<div
			role="status"
			className="shrink-0 border-b px-3 py-2 text-xs text-muted-foreground"
		>
			{t(notice)}
		</div>
	);
}

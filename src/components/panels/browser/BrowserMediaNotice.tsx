import { Button } from "@/components/ui/button";
import {
	type BrowserMediaObservation,
	browserMediaNotice,
} from "@/lib/browser/browserMedia";
import { t } from "@/lib/i18n";
import { openExternalUrl } from "@/lib/platform/externalOpen";

export function BrowserMediaNotice({
	media,
	url,
}: {
	media?: BrowserMediaObservation;
	url?: string;
}) {
	const notice = browserMediaNotice(media, url);
	if (!notice) return null;
	const { url: address } = notice;
	return (
		<div
			role="status"
			className="flex shrink-0 items-center gap-2 border-b px-3 py-1 text-xs text-muted-foreground"
		>
			<span className="min-w-0 flex-1">{t(notice.message)}</span>
			{address && (
				<Button
					size="sm"
					variant="ghost"
					onClick={() => void openExternalUrl(address)}
				>
					{t("panels.browser.openInYourBrowser")}
				</Button>
			)}
		</div>
	);
}

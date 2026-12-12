import { ImageOff } from "lucide-react";
import { Button } from "@/components/ui/button";
import { currentLang, t } from "@/lib/i18n";

const HTTP_URL = /^https?:\/\//i;

/** An image on another host, which the app never fetches implicitly (the
 * desktop Content Security Policy keeps img-src to the app and data: URIs).
 * Shows its alt text, and opens an HTTP(S) source in the system browser when
 * the surface supplies its safe opener. */
export function RemoteImagePlaceholder({
	src,
	alt,
	onOpenExternal,
}: {
	src?: string;
	alt?: string;
	onOpenExternal?: (url: string) => void;
}) {
	const openable = typeof src === "string" && HTTP_URL.test(src) ? src : undefined;
	return (
		// UI inside a message: the window's language, not the message's.
		<span
			lang={currentLang()}
			className="my-2 flex items-center gap-2 rounded-lg border border-border bg-muted/40 p-2 text-xs text-muted-foreground"
		>
			<ImageOff className="size-4" />
			<span className="min-w-0 flex-1 truncate">
				{alt || t("common.remoteImage")}
			</span>
			{openable && onOpenExternal ? (
				<Button
					type="button"
					size="xs"
					variant="outline"
					aria-label={t("common.openRemoteImage")}
					onClick={(event) => {
						// Inside a Markdown link, the click must not also follow it.
						event.preventDefault();
						onOpenExternal(openable);
					}}
				>
					{t("common.open")}
				</Button>
			) : null}
		</span>
	);
}

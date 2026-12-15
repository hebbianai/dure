import { ExternalLink } from "lucide-react";
import type { ReactNode } from "react";
import { Button } from "@/components/ui/button";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import { cn } from "@/lib/utils";

/** A link in a teammate's or an agent's text: a button that opens the
 * address in the system browser, like SafeMarkdown's. It has no `href`, so
 * no WebView gesture (its context menu's "Open Link", a middle click, a
 * drag) can navigate the app to it. */
export function TeamExternalLink({
	href,
	className,
	children,
}: {
	href: string;
	className?: string;
	children: ReactNode;
}) {
	return (
		<Button
			type="button"
			variant="link"
			size="xs"
			title={href}
			data-team-link=""
			className={cn(
				"h-auto max-w-full gap-0.5 p-0 text-left align-baseline font-[inherit] text-[length:inherit] whitespace-normal [overflow-wrap:anywhere] text-link underline decoration-link/40 underline-offset-2 hover:decoration-link",
				className,
			)}
			onClick={() => void openExternalUrl(href)}
		>
			{children}
			<ExternalLink aria-hidden="true" className="size-[0.8em] shrink-0" />
		</Button>
	);
}

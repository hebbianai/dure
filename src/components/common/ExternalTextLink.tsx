import { ExternalLink } from "lucide-react";
import type { ReactNode } from "react";
import { LinkMenu } from "@/components/common/LinkMenu";
import { Button } from "@/components/ui/button";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import { cn } from "@/lib/utils";

/** A web link among words: a button that opens the
 * address in the system browser, like SafeMarkdown's. It has no `href`, so
 * no WebView gesture (its context menu's "Open Link", a middle click, a
 * drag) can navigate the app to it. */
export function ExternalTextLink({
	href,
	className,
	textOnly,
	children,
}: {
	href: string;
	className?: string;
	/** Short references inside a quiet sentence share its type and need no icon. */
	textOnly?: boolean;
	children: ReactNode;
}) {
	const open = () => void openExternalUrl(href);
	return (
		<LinkMenu url={href} onOpen={open}>
			<Button
				type="button"
				role={textOnly ? "link" : undefined}
				variant="link"
				size="xs"
				title={href}
				className={cn(
					"h-auto max-w-full gap-0.5 p-0 text-left align-baseline font-[inherit] text-[length:inherit] whitespace-normal [overflow-wrap:anywhere] text-link underline decoration-link/40 underline-offset-2 hover:decoration-link",
					textOnly && "border-0 text-inherit leading-[inherit] decoration-current",
					className,
				)}
				onClick={open}
			>
				{children}
				{!textOnly && <ExternalLink aria-hidden="true" className="size-[0.8em] shrink-0" />}
			</Button>
		</LinkMenu>
	);
}

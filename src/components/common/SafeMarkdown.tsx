import { ExternalLink } from "lucide-react";
import { type CSSProperties, memo, useMemo } from "react";
import Markdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { MarkdownCodeBlock } from "@/components/common/MarkdownCodeBlock";
import { MarkdownList } from "@/components/common/MarkdownList";
import { RemoteImagePlaceholder } from "@/components/common/RemoteImagePlaceholder";
import { Button } from "@/components/ui/button";
import { messageLang } from "@/lib/i18n";
import { cn } from "@/lib/utils";

function containsImageNode(value: unknown): boolean {
	if (typeof value !== "object" || value === null) return false;
	const node = value as { tagName?: unknown; children?: unknown };
	return (
		node.tagName === "img" ||
		(Array.isArray(node.children) && node.children.some(containsImageNode))
	);
}

/** Synchronous, inert GFM rendering for service/provider-owned Markdown.
 * Raw HTML and implicit remote media are disabled. HTTP(S) navigation only
 * exists when the owning product surface supplies its safe opener. */
export const SafeMarkdown = memo(function SafeMarkdown({
	markdown,
	onOpenExternal,
	className,
	style,
}: {
	markdown: string;
	onOpenExternal?: (url: string) => void;
	className?: string;
	/** Inline overrides for surfaces whose type must beat `.prose-terminal`'s
	 * unlayered base (utility classes lose to it by cascade-layer order). */
	style?: CSSProperties;
}) {
	// Renderer functions are React component types; preserve them across text updates.
	const components = useMemo<Components>(
		() => ({
			ul: ({ node: _node, ...props }) => <MarkdownList {...props} />,
			ol: ({ node: _node, ...props }) => <MarkdownList {...props} ordered />,
			pre: MarkdownCodeBlock,
			a: ({ href, children, node }) => {
				const wrapsImage = containsImageNode(node);
				if (!href || !/^https?:\/\//i.test(href) || !onOpenExternal) {
					return <span>{children}</span>;
				}
				// A linked image already owns one explicit image-open action below.
				// Dropping the outer link prevents nested buttons and double opens.
				if (wrapsImage) return <span>{children}</span>;
				return (
					<Button
						type="button"
						variant="link"
						size="xs"
						// The text's own size: a link reads as part of its sentence,
						// and a long address wraps inside its column like the text.
						className="h-auto max-w-full whitespace-normal p-0 text-left align-baseline text-[length:inherit] [overflow-wrap:anywhere]"
						onClick={() => onOpenExternal(href)}
					>
						{children}
						<ExternalLink className="size-3" />
					</Button>
				);
			},
			img: ({ src, alt }) => (
				<RemoteImagePlaceholder
					src={typeof src === "string" ? src : undefined}
					alt={alt}
					onOpenExternal={onOpenExternal}
				/>
			),
		}),
		[onOpenExternal],
	);
	return (
		<div
			data-selectable
			// The text's own language where the window's would wrap it wrong
			// (line-breaking.css).
			lang={messageLang(markdown)}
			className={cn(
				"prose-terminal max-w-none text-sm text-foreground",
				className,
			)}
			style={style}
		>
			<Markdown skipHtml remarkPlugins={[remarkGfm]} components={components}>
				{markdown}
			</Markdown>
		</div>
	);
});

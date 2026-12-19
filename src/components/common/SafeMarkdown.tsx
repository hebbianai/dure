import { ExternalLink, File } from "lucide-react";
import { type CSSProperties, memo, type ReactNode, useMemo } from "react";
import Markdown, {
	type Components,
	defaultUrlTransform,
	type UrlTransform,
} from "react-markdown";
import remarkGfm from "remark-gfm";
import { MarkdownCodeBlock } from "@/components/common/MarkdownCodeBlock";
import { MarkdownList } from "@/components/common/MarkdownList";
import { RemoteImagePlaceholder } from "@/components/common/RemoteImagePlaceholder";
import { Button } from "@/components/ui/button";
import { messageLang } from "@/lib/i18n";
import { cn } from "@/lib/utils";

/** What opens the file a link's destination names; undefined when it names
 * none. */
export type FileLinkOpener = (href: string) => (() => void) | null | undefined;

function containsImageNode(value: unknown): boolean {
	if (typeof value !== "object" || value === null) return false;
	const node = value as { tagName?: unknown; children?: unknown };
	return (
		node.tagName === "img" ||
		(Array.isArray(node.children) && node.children.some(containsImageNode))
	);
}

/** react-markdown's own rule drops a destination such as `app.ts:12` or
 * `file:///a.csv` as an unsafe scheme. A link reads its destination as
 * written: the renderer below decides what it may open, and never puts one
 * in the document. */
const writtenLinkTarget: UrlTransform = (url, key) =>
	key === "href" ? url : defaultUrlTransform(url);

function MarkdownLink({
	onOpen,
	children,
}: {
	onOpen: () => void;
	children: ReactNode;
}) {
	return (
		<Button
			type="button"
			variant="link"
			size="xs"
			// The text's own size: a link reads as part of its sentence,
			// and a long address wraps inside its column like the text.
			className="h-auto max-w-full whitespace-normal p-0 text-left align-baseline text-[length:inherit] [overflow-wrap:anywhere]"
			onClick={onOpen}
		>
			{children}
		</Button>
	);
}

/** Synchronous, inert GFM rendering for service/provider-owned Markdown.
 * Raw HTML and implicit remote media are disabled. HTTP(S) navigation and
 * opening a file only exist when the owning product surface supplies their
 * openers; any other link is its text. */
export const SafeMarkdown = memo(function SafeMarkdown({
	markdown,
	onOpenExternal,
	fileLinks,
	className,
	style,
}: {
	markdown: string;
	onOpenExternal?: (url: string) => void;
	fileLinks?: FileLinkOpener;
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
				// A linked image already owns one explicit image-open action below.
				// Dropping the outer link prevents nested buttons and double opens.
				if (!href || containsImageNode(node)) return <span>{children}</span>;
				if (/^https?:\/\//i.test(href)) {
					return onOpenExternal ? (
						<MarkdownLink onOpen={() => onOpenExternal(href)}>
							{children}
							<ExternalLink className="size-3" />
						</MarkdownLink>
					) : (
						<span>{children}</span>
					);
				}
				const openFile = fileLinks?.(href);
				return openFile ? (
					<MarkdownLink onOpen={openFile}>
						{children}
						<File className="size-3" />
					</MarkdownLink>
				) : (
					<span>{children}</span>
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
		[onOpenExternal, fileLinks],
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
			<Markdown
				skipHtml
				remarkPlugins={[remarkGfm]}
				components={components}
				urlTransform={writtenLinkTarget}
			>
				{markdown}
			</Markdown>
		</div>
	);
});

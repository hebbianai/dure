import { ExternalLink } from "lucide-react";
import {
	type CSSProperties,
	memo,
	type ReactNode,
	useId,
	useMemo,
	useRef,
} from "react";
import Markdown, {
	type Components,
	defaultUrlTransform,
	type UrlTransform,
} from "react-markdown";
import remarkGfm from "remark-gfm";
import { LinkMenu } from "@/components/common/LinkMenu";
import { MarkdownCodeBlock } from "@/components/common/MarkdownCodeBlock";
import { MarkdownList } from "@/components/common/MarkdownList";
import { MarkdownTableCell } from "@/components/common/MarkdownTableCell";
import { RemoteImagePlaceholder } from "@/components/common/RemoteImagePlaceholder";
import { remarkFilePathLinks } from "@/lib/files/markdownFilePaths";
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

/** The pointer's travel, in pixels, that makes a press a text selection. */
const SELECTING = 3;

/** A link in the text. Its words are plain inline text: a long path breaks
 * like the rest of its sentence, and a person can select it to copy it, which
 * browsers don't allow from inside a control. The control after the last word
 * (a web link's icon; nothing for a file), named by the words, lets the
 * keyboard open the link too. */
export function MarkdownLink({
	url,
	onOpen,
	children,
}: {
	/** The address of a link that leaves the app, which marks it with an icon
	 * and gives it the link menu; a file link is its words alone. */
	url?: string;
	onOpen: () => void;
	children: ReactNode;
}) {
	const words = useId();
	const press = useRef({ x: 0, y: 0 });
	const link = (
		// The button's own click, also from the keyboard, arrives here as well.
		<span
			className="cursor-pointer rounded-sm font-medium text-primary underline-offset-4 box-decoration-clone [overflow-wrap:anywhere] hover:underline has-focus-visible:ring-2 has-focus-visible:ring-ring/50"
			onMouseDown={(event) => {
				press.current = { x: event.clientX, y: event.clientY };
			}}
			onClick={(event) => {
				const { x, y } = press.current;
				const byPointer = event.detail > 0;
				const travel = Math.hypot(event.clientX - x, event.clientY - y);
				if (!byPointer || travel <= SELECTING) onOpen();
			}}
		>
			<span id={words}>{children}</span>
			{/* The word joiner keeps the icon on the last word's line; as
			    generated content, it stays out of what is copied. */}
			<span className="whitespace-nowrap before:content-['\2060']">
				<button
					type="button"
					aria-labelledby={words}
					className={url ? "ml-1 inline outline-none" : "outline-none"}
				>
					{url && <ExternalLink className="inline size-3 align-[-0.2em]" />}
				</button>
			</span>
		</span>
	);
	return url ? (
		<LinkMenu url={url} onOpen={onOpen}>
			{link}
		</LinkMenu>
	) : (
		link
	);
}

/** Synchronous, inert GFM rendering for service/provider-owned Markdown.
 * Raw HTML and implicit remote media are disabled. HTTP(S) navigation and
 * opening a file only exist when the owning product surface supplies their
 * openers; any other link is its text. With a file opener, paths link too. */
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
			th: ({ node: _node, ...props }) => <MarkdownTableCell header {...props} />,
			td: ({ node: _node, ...props }) => <MarkdownTableCell {...props} />,
			a: ({ href, children, node }) => {
				// A linked image already owns one explicit image-open action below.
				// Dropping the outer link prevents nested buttons and double opens.
				if (!href || containsImageNode(node)) return <span>{children}</span>;
				if (/^https?:\/\//i.test(href)) {
					return onOpenExternal ? (
						<MarkdownLink
							url={href}
							onOpen={() => onOpenExternal(href)}
						>
							{children}
						</MarkdownLink>
					) : (
						<span>{children}</span>
					);
				}
				const openFile = fileLinks?.(href);
				return openFile ? (
					<MarkdownLink onOpen={openFile}>{children}</MarkdownLink>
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
				remarkPlugins={fileLinks ? [remarkGfm, remarkFilePathLinks] : [remarkGfm]}
				components={components}
				urlTransform={writtenLinkTarget}
			>
				{markdown}
			</Markdown>
		</div>
	);
});

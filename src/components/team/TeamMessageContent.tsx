import { type CSSProperties, Fragment, memo, type ReactNode, useMemo } from "react";
import { CopyableCodeBlock } from "@/components/common/MarkdownCodeBlock";
import { MarkdownTableCell } from "@/components/common/MarkdownTableCell";
import { type FileLinkOpener, MarkdownLink } from "@/components/common/SafeMarkdown";
import { ExternalTextLink } from "@/components/common/ExternalTextLink";
import { filePathOfCode, filePathsInWords } from "@/lib/files/markdownFilePaths";
import {
	type ContentBlock,
	type ContentInline,
	parseMessageContent,
} from "@/lib/team/messageContent";
import { messageLang } from "@/lib/i18n";
import type { TeamPrincipal } from "@/lib/team/teamModel";
import { cn } from "@/lib/utils";

interface RenderContext {
	/** The principal a written `@handle` names, when the message mentions it
	 * by id; any other handle stays text. */
	mention(handle: string): TeamPrincipal | undefined;
	viewer: string;
	/** Opens the files the words name; without it a path is its words. */
	files?: FileLinkOpener;
}

type Renderers<Node extends { type: string }> = {
	[Type in Node["type"]]: (
		node: Extract<Node, { type: Type }>,
		context: RenderContext,
	) => ReactNode;
};

function inlines(nodes: readonly ContentInline[], context: RenderContext): ReactNode {
	return nodes.map((node, index) => (
		<Fragment key={`${index}:${node.type}`}>
			{(INLINE[node.type] as (each: ContentInline, at: RenderContext) => ReactNode)(
				node,
				context,
			)}
		</Fragment>
	));
}

function blocks(nodes: readonly ContentBlock[], context: RenderContext): ReactNode {
	return nodes.map((node, index) => (
		<Fragment key={`${index}:${node.type}`}>
			{(BLOCK[node.type] as (each: ContentBlock, at: RenderContext) => ReactNode)(
				node,
				context,
			)}
		</Fragment>
	));
}

/** One renderer per node of the typed tree. Nothing here takes HTML: a node
 * becomes an element with its text as text. */
const INLINE: Renderers<ContentInline> = {
	// A path among the words opens its file, by the rule and with the link
	// the agent's Chat uses (#2908).
	text: (node, { files }) =>
		files
			? filePathsInWords(node.text).map(({ words, file }, index) => {
					const open = file === undefined ? undefined : files(file);
					return (
						<Fragment key={`${index}`}>{open ? <MarkdownLink onOpen={open}>{words}</MarkdownLink> : words}</Fragment>
					);
				})
			: node.text,
	break: () => <br />,
	code: (node, { files }) => {
		const file = files && filePathOfCode(node.text);
		const open = file === undefined ? undefined : files?.(file);
		const code = <code>{node.text}</code>;
		return open ? <MarkdownLink onOpen={open}>{code}</MarkdownLink> : code;
	},
	strong: (node, context) => <strong>{inlines(node.children, context)}</strong>,
	emphasis: (node, context) => <em>{inlines(node.children, context)}</em>,
	strike: (node, context) => <del>{inlines(node.children, context)}</del>,
	// A link's own words stay as written: one press opens one thing.
	link: (node, context) => (
		<ExternalTextLink href={node.href}>{inlines(node.children, { ...context, files: undefined })}</ExternalTextLink>
	),
	// A link to a file opens it as the agent's Chat does (#2908). Where its
	// author's files cannot be read, it is the text it was written as.
	file_link: (node, context) => {
		const open = context.files?.(node.file);
		return open ? (
			<MarkdownLink onOpen={open}>{inlines(node.children, { ...context, files: undefined })}</MarkdownLink>
		) : (
			<>
				[{inlines(node.children, context)}]({node.file})
			</>
		);
	},
	mention: (node, context) => {
		const principal = context.mention(node.handle);
		if (!principal) return `@${node.handle}`;
		return (
			<span
				data-mention={principal.kind}
				title={principal.name}
				className={cn(
					"rounded-sm px-0.5 font-medium text-foreground",
					principal.id === context.viewer
						? "bg-status-warn/12"
						: "bg-glass-tint-selected",
				)}
			>
				@{node.handle}
			</span>
		);
	},
};

/** A heading keeps its level for the outline; `.prose-message` scales h1–h4
 * clearly above body prose so sections stand out in a message. */
const HEADINGS = ["h1", "h2", "h3", "h4", "h5", "h6"] as const;

const BLOCK: Renderers<ContentBlock> = {
	paragraph: (node, context) => <p>{inlines(node.children, context)}</p>,
	heading: (node, context) => {
		const Heading = HEADINGS[Math.min(Math.max(node.level, 1), 6) - 1];
		return <Heading>{inlines(node.children, context)}</Heading>;
	},
	code_block: (node) => (
		<CopyableCodeBlock copyText={() => node.text}>
			<code data-language={node.language}>{node.text}</code>
		</CopyableCodeBlock>
	),
	quote: (node, context) => <blockquote>{blocks(node.children, context)}</blockquote>,
	list: (node, context) => {
		const List = node.ordered ? "ol" : "ul";
		return (
			<List start={node.start}>
				{node.items.map((item, index) => (
					<li key={`${index}`}>{Array.isArray(item) ? inlines(item, context) : blocks(item.blocks, context)}</li>
				))}
			</List>
		);
	},
	// A table scrolls sideways inside the message rather than widen it, its
	// columns as wide as their cells (`MarkdownTableCell`).
	table: (node, context) => (
		<table>
			<thead>
				<tr>
					{node.head.map((cell, column) => (
						<MarkdownTableCell
							key={`${column}`}
							header
							style={{ textAlign: node.align[column] ?? undefined }}
						>
							{inlines(cell, context)}
						</MarkdownTableCell>
					))}
				</tr>
			</thead>
			{node.rows.length > 0 && (
				<tbody>
					{node.rows.map((row, index) => (
						<tr key={`${index}`}>
							{row.map((cell, column) => (
								<MarkdownTableCell key={`${column}`} style={{ textAlign: node.align[column] ?? undefined }}>
									{inlines(cell, context)}
								</MarkdownTableCell>
							))}
						</tr>
					))}
				</tbody>
			)}
		</table>
	),
	rule: () => <hr />,
};

/** The transcript's own type: `.prose-terminal` pins an unlayered size that
 * only an inline style beats (see ChatMarkdown). */
const INHERIT_TYPE: CSSProperties = { fontSize: "inherit", lineHeight: "inherit" };

/** A message body as the one parser reads it (section 12): never HTML, links
 * only to the web or a mail address and opened outside the app, and a
 * mention marked only for a principal the message names. With `files`, the
 * paths it names open in Dure. Its blocks wear the agent chat's prose
 * styles, so both read alike. */
export const TeamMessageContent = memo(function TeamMessageContent({
	body,
	mentions,
	viewer,
	files,
	className,
	literalQuote,
}: {
	body: string;
	/** The principals the message mentions. */
	mentions: readonly TeamPrincipal[];
	viewer: string;
	/** Opens the files the message names, where its author's files can be
	 * read. */
	files?: FileLinkOpener;
	className?: string;
	/** Keep the full destination of a link and other quoted syntax visible
	 * when the person reviews a forwarding request and after they send it. */
	literalQuote?: boolean;
}) {
	const tree = useMemo(() => {
		if (literalQuote) {
			const at = body.search(/^> /m);
			const quote = body.slice(at);
			if ((at === 0 || body.slice(0, at).endsWith("\n\n")) && quote.split("\n").every((line) => line.startsWith("> "))) return (
				<>
					{at > 0 && <p>{body.slice(0, at - 2)}</p>}
					<blockquote className="whitespace-pre-wrap">{quote.replace(/^> /gm, "")}</blockquote>
				</>
			);
		}
		return parseMessageContent(body);
	}, [body, literalQuote]);
	const context = useMemo<RenderContext>(() => {
		const byHandle = new Map(mentions.map((each) => [each.handle, each]));
		return { mention: (handle) => byHandle.get(handle), viewer, files };
	}, [mentions, viewer, files]);
	return (
		<div
			data-selectable
			lang={messageLang(body)}
			className={cn(
				"prose-terminal prose-flush prose-message max-w-none min-w-0 break-words text-foreground",
				className,
			)}
			style={INHERIT_TYPE}
		>
			{Array.isArray(tree) ? blocks(tree, context) : tree}
		</div>
	);
});

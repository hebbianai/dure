import { type CSSProperties, Fragment, memo, type ReactNode, useMemo } from "react";
import { CopyableCodeBlock } from "@/components/common/MarkdownCodeBlock";
import { MarkdownTableCell } from "@/components/common/MarkdownTableCell";
import { TeamExternalLink } from "@/components/team/TeamExternalLink";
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
	text: (node) => node.text,
	break: () => <br />,
	code: (node) => <code>{node.text}</code>,
	strong: (node, context) => <strong>{inlines(node.children, context)}</strong>,
	emphasis: (node, context) => <em>{inlines(node.children, context)}</em>,
	strike: (node, context) => <del>{inlines(node.children, context)}</del>,
	link: (node, context) => (
		<TeamExternalLink href={node.href}>{inlines(node.children, context)}</TeamExternalLink>
	),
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

/** A heading keeps its level for the outline; `.prose-message` gives the
 * six of them three sizes that fit a message. */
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
					<li key={`${index}`}>{inlines(item, context)}</li>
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
 * mention marked only for a principal the message names. Its blocks wear
 * the agent chat's prose styles, so both read alike. */
export const TeamMessageContent = memo(function TeamMessageContent({
	body,
	mentions,
	viewer,
	className,
}: {
	body: string;
	/** The principals the message mentions. */
	mentions: readonly TeamPrincipal[];
	viewer: string;
	className?: string;
}) {
	const tree = useMemo(() => parseMessageContent(body), [body]);
	const context = useMemo<RenderContext>(() => {
		const byHandle = new Map(mentions.map((each) => [each.handle, each]));
		return { mention: (handle) => byHandle.get(handle), viewer };
	}, [mentions, viewer]);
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
			{blocks(tree, context)}
		</div>
	);
});

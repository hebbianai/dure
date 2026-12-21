import type { ComponentProps } from "react";

/** A cell of a rendered table, in Chat and in a team message. Its words sit
 * in a box as wide as they are, up to about 40 characters (`.prose-cell` in
 * index.css), so a table keeps its columns' natural widths and scrolls
 * sideways when they are wider than the text around it, rather than
 * squeezing every column: short labels stay on one line, and only a long
 * cell wraps. The box is inline, so the cell's alignment still applies. */
export function MarkdownTableCell({
	header = false,
	children,
	...props
}: ComponentProps<"td"> & { header?: boolean }) {
	const words = <span className="prose-cell">{children}</span>;
	return header ? <th {...props}>{words}</th> : <td {...props}>{words}</td>;
}

/** The part of a rendered Markdown tree (hast) that holds text: text leaves
 * under element branches, syntax-highlight spans included. */
export interface MarkdownTextNode {
	readonly type: string;
	readonly value?: string;
	readonly children?: readonly MarkdownTextNode[];
}

function textOf(node: MarkdownTextNode): string {
	if (node.type === "text") return node.value ?? "";
	return node.children?.map(textOf).join("") ?? "";
}

/** The text of a fenced code block exactly as written between its fences.
 * The renderer ends every non-empty block with one newline of its own; that
 * one is dropped so a pasted command waits for Enter instead of running. */
export function codeBlockText(node: MarkdownTextNode): string {
	const text = textOf(node);
	return text.endsWith("\n") ? text.slice(0, -1) : text;
}

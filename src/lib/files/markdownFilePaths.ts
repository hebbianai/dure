// The file paths a message names, as links (#2908): the words then open the
// way a Markdown link to a file does, through the surface's file opener.
// Paths are found by the rule a click in a terminal follows.
import { hasFileExtension } from "@/lib/files/fileLocation";
import {
	type TextPathLink,
	textPathLinks,
} from "@/lib/terminal/interaction/terminalLinks";

/** The part of a Markdown tree this reads: mdast's nodes. */
interface MarkdownNode {
	type: string;
	value?: string;
	url?: string;
	children?: MarkdownNode[];
}

/** Code blocks and links are left as they are, and what is inside them. */
const LEFT_ALONE = new Set([
	"code",
	"link",
	"linkReference",
	"definition",
	"html",
]);

/** A remark plugin: the paths in a message's words and the code spans that
 * are one path become links to them, as if written `[path](path)`. */
export function remarkFilePathLinks() {
	return (tree: unknown) => {
		linkPaths(tree as MarkdownNode);
	};
}

function linkPaths(node: MarkdownNode): void {
	if (!node.children || LEFT_ALONE.has(node.type)) return;
	node.children = node.children.flatMap((child) => {
		if (child.type === "text") return linkedWords(child.value ?? "");
		if (child.type === "inlineCode") return linkedCode(child);
		linkPaths(child);
		return [child];
	});
}

/** Paths a message names: a file in a folder, by its name or a line
 * (`src/app.ts`, `/srv/out/report.csv`, `config/app:3`), or a folder from
 * home or the agent's folder (`~/notes`, `./dist`). The terminal shows its
 * links only while a key is held; a message shows them all, so it leaves
 * out what is as often something else: a name alone (`Node.js`,
 * `console.log`, `README.md`), a host's port (`db.local:5432`), an address
 * (`/api/v1/users`) and a pattern (`src/*.ts`). */
function namedPaths(text: string): TextPathLink[] {
	return textPathLinks(text).filter(
		({ path, line }) =>
			/[\\/]/.test(path) &&
			!/[*?{}]/.test(path) &&
			(line !== undefined ||
				hasFileExtension(path) ||
				/^(?:~|\.{1,2})[\\/]/.test(path)),
	);
}

function linkedWords(text: string): MarkdownNode[] {
	const links = namedPaths(text);
	if (links.length === 0) return [{ type: "text", value: text }];
	const nodes: MarkdownNode[] = [];
	let at = 0;
	for (const link of links) {
		if (link.start > at)
			nodes.push({ type: "text", value: text.slice(at, link.start) });
		nodes.push({
			type: "link",
			url: pathHref(link),
			children: [{ type: "text", value: text.slice(link.start, link.end) }],
		});
		at = link.end;
	}
	if (at < text.length) nodes.push({ type: "text", value: text.slice(at) });
	return nodes;
}

function linkedCode(code: MarkdownNode): MarkdownNode[] {
	const written = code.value ?? "";
	const [link, ...others] = namedPaths(written);
	const whole =
		link !== undefined &&
		others.length === 0 &&
		written.slice(0, link.start).trim() === "" &&
		written.slice(link.end).trim() === "";
	return whole
		? [{ type: "link", url: pathHref(link), children: [code] }]
		: [code];
}

/** The link's destination, read back by `fileLocationFromHref`: the path
 * with its `%` and `#` escaped, so that they stay part of its name, and its
 * line and column. */
function pathHref({ path, line, column }: TextPathLink): string {
	const name = path.replace(/[%#]/g, (character) =>
		encodeURIComponent(character),
	);
	if (line === undefined) return name;
	return column === undefined ? `${name}:${line}` : `${name}:${line}:${column}`;
}

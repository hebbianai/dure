// The file paths a message names become links (#2908), opened the way a
// Markdown link to a file is. Paths are found by the terminal's rule.
import { hasFileExtension } from "@/lib/files/fileLocation";
import { type TextPathLink, textPathLinks } from "@/lib/terminal/interaction/terminalLinks";

type MarkdownNode = { type: string; value?: string; url?: string; children?: MarkdownNode[] };

/** Code blocks, links and what is inside them stay as written. */
const LEFT_ALONE = new Set(["code", "link", "linkReference", "definition", "html"]);

/** A remark plugin: paths in a message's words, and code spans that are one
 * path, become links to them, as if written `[path](path)`. */
export const remarkFilePathLinks = () => (tree: unknown) => linkPaths(tree as MarkdownNode);

function linkPaths(node: MarkdownNode): void {
	if (!node.children || LEFT_ALONE.has(node.type)) return;
	node.children = node.children.flatMap((child) => {
		if (child.type === "text") return linkedWords(child.value ?? "");
		if (child.type === "inlineCode") return linkedCode(child);
		linkPaths(child);
		return [child];
	});
}

/** A file in a folder, by its name or a line (`src/app.ts`, `config/app:3`),
 * or a folder from home or the agent's folder (`~/notes`, `./dist`). A
 * message shows every link, unlike a terminal, so it leaves out what is as
 * often something else: a name alone (`console.log`), a port
 * (`db.local:5432`), an address (`/api/v1/users`), a pattern (`src/*.ts`). */
const namedPaths = (text: string) =>
	textPathLinks(text).filter(
		({ path, line }) =>
			/[\\/]/.test(path) &&
			!/[*?{}]/.test(path) &&
			(line !== undefined || hasFileExtension(path) || /^(~|\.{1,2})[\\/]/.test(path)),
	);

/** A destination `fileLocationFromHref` reads back: the path, with `%` and
 * `#` escaped as part of its name, then its line and column. */
const destination = ({ path, line, column }: TextPathLink) =>
	[path.replace(/[%#]/g, encodeURIComponent), line, column].filter((part) => part !== undefined).join(":");

/** `text` in pieces, in order: its words, and each path among them with the
 * destination of its file. For a renderer that is not Markdown's. */
export function filePathsInWords(text: string): { words: string; file?: string }[] {
	const pieces: { words: string; file?: string }[] = [];
	let at = 0;
	for (const link of namedPaths(text)) {
		pieces.push(
			{ words: text.slice(at, link.start) },
			{ words: text.slice(link.start, link.end), file: destination(link) },
		);
		at = link.end;
	}
	pieces.push({ words: text.slice(at) });
	return pieces.filter(({ words }) => words);
}

/** The destination of the file a code span names, when it is one path and
 * nothing else. */
export function filePathOfCode(code: string): string | undefined {
	const written = code.trim();
	const [link, ...others] = namedPaths(written);
	const whole = link && !others.length && link.start === 0 && link.end === written.length;
	return whole ? destination(link) : undefined;
}

const linkedWords = (text: string): MarkdownNode[] =>
	filePathsInWords(text).map(({ words, file }) => linkTo(file, { type: "text", value: words }));

const linkedCode = (code: MarkdownNode): MarkdownNode[] => [linkTo(filePathOfCode(code.value ?? ""), code)];

/** `child` as a link to `file`; as it is without one. */
const linkTo = (file: string | undefined, child: MarkdownNode): MarkdownNode =>
	file === undefined ? child : { type: "link", url: file, children: [child] };

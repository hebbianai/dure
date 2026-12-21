import { describe, expect, it } from "vitest";
import { fileLocationFromHref } from "./fileLocation";
import { filePathOfCode, filePathsInWords, remarkFilePathLinks } from "./markdownFilePaths";

type Node = { type: string; value?: string; url?: string; children?: Node[] };

const text = (value: string): Node => ({ type: "text", value });
const code = (value: string): Node => ({ type: "inlineCode", value });
const paragraph = (...children: Node[]): Node => ({
	type: "paragraph",
	children,
});

function linked(...children: Node[]): Node[] {
	const tree: Node = { type: "root", children };
	remarkFilePathLinks()(tree);
	return tree.children ?? [];
}

describe("the paths a message names, as links", () => {
	it("links a path with a folder in the words, keeping the words around it", () => {
		expect(
			linked(paragraph(text("The review is in /home/me/briefs/review.md."))),
		).toEqual([
			paragraph(
				text("The review is in "),
				{
					type: "link",
					url: "/home/me/briefs/review.md",
					children: [text("/home/me/briefs/review.md")],
				},
				text("."),
			),
		]);
	});

	it("keeps a name alone as a word, in the words and in backticks", () => {
		expect(
			linked(
				paragraph(
					text("Built with Node.js, e.g. README.md and "),
					code("README.md"),
					text(" "),
					code("console.log"),
					text(", fixed in app.ts:12 and src/app.ts:12."),
				),
			),
		).toEqual([
			paragraph(
				text("Built with Node.js, e.g. README.md and "),
				code("README.md"),
				text(" "),
				code("console.log"),
				text(", fixed in app.ts:12 and "),
				{
					type: "link",
					url: "src/app.ts:12",
					children: [text("src/app.ts:12")],
				},
				text("."),
			),
		]);
	});

	it("keeps addresses, ports and patterns as words, and links folders from home or the agent's folder", () => {
		const words = [
			code("/api/v1/users"),
			text(" on "),
			code("db.local:5432"),
			text(" matches src/**/*.test.ts and /home/me/project, not "),
			code("~/notes"),
			text(" or ./dist."),
		];
		const [linkedParagraph] = linked(paragraph(...words));
		expect(
			linkedParagraph?.children
				?.filter((node) => node.type === "link")
				.map((node) => node.url),
		).toEqual(["~/notes", "./dist"]);
	});

	it("links a code span only when it is one path, with its line", () => {
		expect(
			linked(
				paragraph(
					code(" src/app.ts:12 "),
					text(" "),
					code("cat src/app.ts"),
					text(" "),
					code("pnpm test"),
				),
			),
		).toEqual([
			paragraph(
				{
					type: "link",
					url: "src/app.ts:12",
					children: [code(" src/app.ts:12 ")],
				},
				text(" "),
				code("cat src/app.ts"),
				text(" "),
				code("pnpm test"),
			),
		]);
	});

	it("leaves code blocks, links and what is inside them alone", () => {
		const block: Node = { type: "code", value: "/home/me/a.md" };
		const link: Node = {
			type: "link",
			url: "https://example.com",
			children: [text("see /home/me/a.md")],
		};
		expect(linked(block, paragraph(link))).toEqual([block, paragraph(link)]);
	});

	it("links paths inside emphasis, lists and tables", () => {
		const [list] = linked({
			type: "list",
			children: [
				{
					type: "listItem",
					children: [
						paragraph({ type: "strong", children: [text("~/notes.md")] }),
					],
				},
			],
		});
		expect(
			list?.children?.[0]?.children?.[0]?.children?.[0]?.children?.[0],
		).toMatchObject({
			type: "link",
			url: "~/notes.md",
		});
	});

	it("writes a destination that reads back as the same path and line", () => {
		const [p] = linked(paragraph(text("See docs/50%off#2.md:7:3 now")));
		const link = p?.children?.find((node) => node.type === "link");
		expect(link?.children).toEqual([text("docs/50%off#2.md:7:3")]);
		expect(fileLocationFromHref(link?.url ?? "")).toEqual({
			path: "docs/50%off#2.md",
			line: 7,
			column: 3,
		});
	});
});

describe("the paths a message names, for a renderer that is not Markdown's", () => {
	it("gives the words in order, each path with its file", () => {
		expect(filePathsInWords("Fixed in src/app.ts:12, see README.md.")).toEqual([
			{ words: "Fixed in " },
			{ words: "src/app.ts:12", file: "src/app.ts:12" },
			{ words: ", see README.md." },
		]);
		expect(filePathsInWords("docs/50%off.md")).toEqual([{ words: "docs/50%off.md", file: "docs/50%25off.md" }]);
		expect(filePathsInWords("No file here.")).toEqual([{ words: "No file here." }]);
		expect(filePathsInWords("")).toEqual([]);
	});

	it("reads a code span that is one path and nothing else", () => {
		expect(filePathOfCode(" src/app.ts:12 ")).toBe("src/app.ts:12");
		expect(filePathOfCode("cat src/app.ts")).toBeUndefined();
		expect(filePathOfCode("console.log")).toBeUndefined();
		expect(filePathOfCode("")).toBeUndefined();
	});
});

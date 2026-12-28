import { describe, expect, it } from "vitest";
import vectors from "../../../crates/dure-app/team/testdata/content-v1.json";
import {
	type ContentBlock,
	isAllowedLink,
	mentionedHandles,
	messagePreview,
	parseMessageContent,
	questionApart,
} from "@/lib/team/messageContent";

// Count the input once, then the spans searched for delimiters, matched by
// patterns, copied, or walked to balance parentheses. What a pattern reads
// before it fails isn't counted. Keep the hooks local to one synchronous
// parse so the reader needs no instrumentation in production.
function readWork(body: string): number {
	let work = body.length;
	const { indexOf, includes, slice, [Symbol.iterator]: iterate } = String.prototype;
	const { exec } = RegExp.prototype;
	try {
		String.prototype.indexOf = function (needle, from = 0) {
			const at = indexOf.call(this, needle, from);
			work += (at < 0 ? this.length : at + needle.length) - from;
			return at;
		};
		String.prototype.includes = function (needle, from) {
			return this.indexOf(needle, from) !== -1;
		};
		String.prototype.slice = function (from, to) {
			const part = slice.call(this, from, to);
			work += part.length;
			return part;
		};
		String.prototype[Symbol.iterator] = function () {
			work += this.length;
			return iterate.call(this);
		};
		RegExp.prototype.exec = function (text) {
			const match = exec.call(this, text);
			work += 1 + (match?.[0].length ?? 0);
			return match;
		};
		parseMessageContent(body);
		return work;
	} finally {
		String.prototype.indexOf = indexOf;
		String.prototype.includes = includes;
		String.prototype.slice = slice;
		String.prototype[Symbol.iterator] = iterate;
		RegExp.prototype.exec = exec;
	}
}

describe("parseMessageContent", () => {
	it.each(vectors.cases.map((row) => [row.name, row] as const))(
		"%s",
		(_name, row) => {
			expect(parseMessageContent(row.body)).toEqual(row.blocks);
		},
	);

	it("never produces a link outside the allowed schemes", () => {
		const links = (blocks: ContentBlock[]): string[] =>
			JSON.stringify(blocks)
				.match(/"href":"[^"]*"/g)
				?.map((match) => JSON.parse(`{${match}}`).href) ?? [];
		for (const row of vectors.cases) {
			for (const href of links(parseMessageContent(row.body))) {
				expect(isAllowedLink(href), `${row.name}: ${href}`).toBe(true);
				expect(href).toMatch(/^(?:https?:\/\/|mailto:)/i);
			}
		}
	});

	it("keeps deep quote prefixes at two levels without growing the stack", () => {
		const deep = "> ".repeat(50_000);
		expect(parseMessageContent(`${deep}words`)).toEqual(parseMessageContent("> > words"));
		expect(parseMessageContent(`- ${deep}words`)).toEqual(parseMessageContent("- > > words"));
	});

	it("still finds a shorter address inside an overlong run", () => {
		const prefix = `https://${"a".repeat(2040)}(`;
		const href = "https://example.com";
		expect(parseMessageContent(`${prefix}${href})`)).toEqual([
			{
				type: "paragraph",
				children: [
					{ type: "text", text: prefix },
					{ type: "link", href, children: [{ type: "text", text: href }] },
					{ type: "text", text: ")" },
				],
			},
		]);
	});

	it("keeps a bare link inside its emphasis and a code span on its line", () => {
		const href = "http://x";
		expect(parseMessageContent(`*${href}*after \`one\` \`two\n\`three\``)).toEqual([
			{
				type: "paragraph",
				children: [
					{ type: "emphasis", children: [{ type: "link", href, children: [{ type: "text", text: href }] }] },
					{ type: "text", text: "after " },
					{ type: "code", text: "one" },
					{ type: "text", text: " `two" },
					{ type: "break" },
					{ type: "code", text: "three" },
				],
			},
		]);
	});

	it("reads a body full of openers and unclosed markers in one pass", () => {
		const of = (unit: string, size: number) =>
			unit.repeat(Math.ceil(size / unit.length)).slice(0, size);
		const prose = readWork(of("The release build is green on every platform. ", 32 * 1024));
		for (const unit of [
			"*a ",
			"_a ",
			"**a ",
			"[a",
			"`a",
			"@ ",
			"](",
			"h",
			"x)",
			// Near-links share an end. A bracketed address stops at the next bracket.
			"(mailto:x",
			"(http:///",
			"[a](https://x(",
			"[a](",
			"[a](x(",
			// Strikethrough, headings, rules and tables, line by line.
			"~~a ",
			"~~",
			"| ",
			"a|b\n|-\n",
			"| a\n|-\n",
			"# a #\n",
			"#\n",
			"- - \n",
			"\\| ",
			// Fences of either mark, runs of backticks, indented list lines.
			"``a ",
			"` `` ",
			"~~~\n",
			"````\n```\n",
			"- a\n  b\n",
			"> ",
			"- a\n  > > b\n",
			"__a ",
		]) {
			const short = readWork(of(unit, 8 * 1024));
			const long = readWork(of(unit, 32 * 1024));
			// Quadrupling the input should take about four times the work.
			// A final partial marker can change where the last link ends.
			expect.soft(long, unit).toBeLessThanOrEqual(4.5 * short);
			// Even linear growth can hide a long search at every opener. Each "@"
			// copies up to a handle's length, about twelve times prose.
			expect.soft(long, unit).toBeLessThan(16 * prose);
		}
	});
});

describe("questionApart", () => {
	it("takes the last paragraph from what a message says before it", () => {
		expect(questionApart("It is ready.\n\n- one\n- two\n\nWhich one?\n")).toEqual({
			words: "It is ready.\n\n- one\n- two",
			question: "Which one?",
		});
		expect(questionApart("Which one?")).toEqual({ words: "", question: "Which one?" });
	});

	it("leaves a message whole that ends with anything else", () => {
		for (const body of ["", "Which?\n\n1. A\n\n2. B", "Run:\n\n```sh\na\n\nb\n```", "A:\n\n| a |\n|---|\n| b |"])
			expect(questionApart(body)).toEqual({ words: body, question: "" });
	});
});

describe("mentionedHandles", () => {
	it("reads mentions before, inside and after a listed quote", () => {
		const body = "- @mina\n  > **@theo**\n  > `@code`\n  @quill\n- @ray";
		expect([...mentionedHandles(parseMessageContent(body))]).toEqual(["mina", "theo", "quill", "ray"]);
	});

	it("reads mentions in headings, table cells and strikethrough", () => {
		const body = "## For @mina\n\n| who | what |\n|---|---|\n| @theo | ~~@quill~~ |";
		expect([...mentionedHandles(parseMessageContent(body))].sort()).toEqual(["mina", "quill", "theo"]);
	});
});

describe("isAllowedLink", () => {
	it.each([
		["https://example.com", true],
		["HTTP://EXAMPLE.COM/a", true],
		["mailto:mina@example.com", true],
		["mailto:nobody", false],
		["https://", false],
		["javascript:alert(1)", false],
		["data:text/html,hi", false],
		["file:///etc/passwd", false],
		["//example.com", false],
		["ftp://example.com", false],
	])("%s → %s", (href, allowed) => {
		expect(isAllowedLink(href)).toBe(allowed);
	});
});

describe("messagePreview", () => {
	it("reads the first words of a listed quote without its markers", () => {
		expect(messagePreview("- > > **Ask** @theo\n- next")).toBe("Ask @theo");
		expect(messagePreview("- first\n  > second")).toBe("first");
	});

	it("is the first line with words, its markup taken away", () => {
		expect(messagePreview("\n\n**Ship** it, @mina — see [the plan](https://x.test)\nsecond line")).toBe(
			"Ship it, @mina — see the plan",
		);
		expect(messagePreview("> quoted `code`\nafter")).toBe("quoted code");
		expect(messagePreview("```\n\nconst a = 1;\n```")).toBe("const a = 1;");
		expect(messagePreview("- first item\n- second")).toBe("first item");
		expect(messagePreview("## Sign-in needed\n\nRun this")).toBe("Sign-in needed");
		expect(messagePreview("---\n| Step | ~~State~~ |\n|---|---|\n| a | b |")).toBe("Step · State");
	});

	it("leaves out controls and the marks that reorder or hide text", () => {
		expect(messagePreview("pay \u202eusd 01\u202c now\u0007")).toBe("pay usd 01 now");
		expect(messagePreview("a\u200b\u2066b\u2069\tc")).toBe("ab c");
		expect(messagePreview("\u202e\u200f\nnext")).toBe("next");
	});

	it("reads a link to a file as its words", () => {
		expect(messagePreview("Changed [the parser](src/lib/parser.ts#L12) and [x](/settings).")).toBe(
			"Changed the parser and [x](/settings).",
		);
	});

	it("is empty when no line has words", () => {
		expect(messagePreview("")).toBe("");
		expect(messagePreview("\u202e \n\t")).toBe("");
	});

	it("ends a long line at the limit, whole characters only", () => {
		const long = `${"😀".repeat(10)}${"a".repeat(200)}`;
		const preview = messagePreview(long, 12);
		expect([...preview]).toHaveLength(12);
		expect(preview.endsWith("…")).toBe(true);
		expect(preview.startsWith("😀".repeat(10))).toBe(true);
	});
});

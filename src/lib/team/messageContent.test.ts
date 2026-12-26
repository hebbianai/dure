import { describe, expect, it } from "vitest";
import vectors from "../../../crates/dure-app/team/testdata/content-v1.json";
import {
	type ContentBlock,
	isAllowedLink,
	mentionedHandles,
	messagePreview,
	parseMessageContent,
} from "@/lib/team/messageContent";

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

	it("reads a body full of openers and unclosed markers in one pass", () => {
		// Relative, not a fixed budget, so a slow machine does not fail it: a
		// body four times longer takes about four times as long when it is
		// read in one pass, and sixteen times as long when it is not.
		const median = (body: string) => {
			const runs = [0, 1, 2].map(() => {
				const started = performance.now();
				parseMessageContent(body);
				return performance.now() - started;
			});
			return runs.sort((a, b) => a - b)[1];
		};
		const of = (unit: string, size: number) =>
			unit.repeat(Math.ceil(size / unit.length)).slice(0, size);
		// And no body of openers costs many times what ordinary prose does.
		const prose = median(of("The release build is green on every platform. ", 32 * 1024));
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
			// Near-links: each place reads up to a link's length, no further,
			// and a bracketed address ends at the next link's bracket.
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
			const short = median(of(unit, 8 * 1024));
			const long = median(of(unit, 32 * 1024));
			expect(long, unit).toBeLessThan(8 * short + 10);
			expect(long, unit).toBeLessThan(25 * prose + 15);
		}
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

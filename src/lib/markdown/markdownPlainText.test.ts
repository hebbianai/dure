import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { markdownPlainText } from "@/lib/markdown/markdownPlainText";

describe("Markdown as the words it shows", () => {
	it("drops emphasis, strikethrough and code marks", () => {
		expect(markdownPlainText("Take **work-313** next")).toBe("Take work-313 next");
		expect(markdownPlainText("__Now__, *then* _later_ ~~never~~")).toBe(
			"Now, then later never",
		);
		expect(markdownPlainText("Run `pnpm test` first")).toBe("Run pnpm test first");
		expect(markdownPlainText("**작업 313** 먼저")).toBe("작업 313 먼저");
	});

	it("shows a code span as it is written", () => {
		expect(markdownPlainText("Rename `**kwargs` and `__init__`")).toBe(
			"Rename **kwargs and __init__",
		);
		expect(markdownPlainText("``a `b` c``")).toBe("a `b` c");
	});

	it("drops the marks around a code span with the span kept", () => {
		expect(markdownPlainText("- **`dure send`** now waits")).toBe(
			"dure send now waits",
		);
		expect(markdownPlainText("See [`foo.ts`](src/foo.ts)")).toBe("See foo.ts");
		expect(markdownPlainText("**Note:** *a* and _`b`_")).toBe("Note: a and b");
	});

	it("keeps a * or _ that marks no words", () => {
		expect(markdownPlainText("Read file_name_here and 2 * 3 * 4")).toBe(
			"Read file_name_here and 2 * 3 * 4",
		);
		expect(markdownPlainText("a**b")).toBe("a**b");
		expect(markdownPlainText("Escaped \\*stars\\*")).toBe("Escaped *stars*");
		expect(markdownPlainText("Match src/**/*.ts and **/*.test.ts")).toBe(
			"Match src/**/*.ts and **/*.test.ts",
		);
		expect(markdownPlainText("Set my__private__var")).toBe("Set my__private__var");
	});

	it("parses on WebKit before 16.4, which the phone runs on: no lookbehind", () => {
		const source = readFileSync(
			fileURLToPath(new URL("./markdownPlainText.ts", import.meta.url)),
			"utf8",
		);
		expect(source).not.toMatch(/\(\?<[=!]/u);
	});

	it("shows a link or an image as its text", () => {
		expect(
			markdownPlainText("See [the issue](https://example.com/1) and ![a chart](c.png)"),
		).toBe("See the issue and a chart");
		expect(markdownPlainText("Open <https://example.com/x>")).toBe(
			"Open https://example.com/x",
		);
	});

	it("drops what opens a heading, a quote or a list item, line by line", () => {
		expect(
			markdownPlainText(
				"## Plan\n> Quoted\n> > twice\n- one\n* two\n3. three\n- [x] done",
			),
		).toBe("Plan\nQuoted\ntwice\none\ntwo\nthree\ndone");
	});

	it("leaves no words for a code fence or a rule", () => {
		expect(markdownPlainText("```ts\nconst a = 1;\n```\n---\nEnd")).toBe(
			"\nconst a = 1;\n\n\nEnd",
		);
	});
});

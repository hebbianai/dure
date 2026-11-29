import { describe, expect, it } from "vitest";
import {
	codeBlockText,
	type MarkdownTextNode,
} from "@/lib/markdown/codeBlockText";

const text = (value: string): MarkdownTextNode => ({ type: "text", value });
const element = (...children: MarkdownTextNode[]): MarkdownTextNode => ({
	type: "element",
	children,
});

describe("codeBlockText", () => {
	it("returns a long single-line command without the renderer's final newline", () => {
		const command = `pnpm exec vitest run ${"src/components/common/".repeat(12)}SafeMarkdown.test.tsx --reporter verbose`;
		expect(codeBlockText(element(element(text(`${command}\n`))))).toBe(command);
	});

	it("keeps the lines of a multi-line block and joins highlighted spans", () => {
		const block = element(
			element(
				element(text("const")),
				text(" a = "),
				element(text("1")),
				text(";\n\nconsole.log(a);\n"),
			),
		);
		expect(codeBlockText(block)).toBe("const a = 1;\n\nconsole.log(a);");
	});

	it("drops only the newline the renderer added, not a blank last line the author wrote", () => {
		expect(codeBlockText(element(element(text("echo hi\n\n"))))).toBe(
			"echo hi\n",
		);
	});

	it("reads comments as no text and an empty block as empty", () => {
		expect(
			codeBlockText(element({ type: "comment", value: "x" }, element())),
		).toBe("");
	});
});

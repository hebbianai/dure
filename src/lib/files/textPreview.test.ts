import { describe, expect, it } from "vitest";
import { decodeTextHead, firstLines, textPreviewOfName } from "@/lib/files/textPreview";

describe("a text file's preview", () => {
	it("is Markdown, HTML, code or text by the file's name", () => {
		expect(textPreviewOfName("notes.md")).toBe("markdown");
		expect(textPreviewOfName("README.MARKDOWN")).toBe("markdown");
		expect(textPreviewOfName("report.html")).toBe("html");
		expect(textPreviewOfName("INDEX.HTM")).toBe("html");
		expect(textPreviewOfName("main.ts")).toBe("code");
		expect(textPreviewOfName("tokens.json")).toBe("code");
		expect(textPreviewOfName("diagram.svg")).not.toBe("html");
		expect(textPreviewOfName("build.log")).toBe("text");
		expect(textPreviewOfName("LICENSE")).toBe("text");
	});

	it("reads only UTF-8 text, and ends a head cut inside a character before it", () => {
		const encode = (text: string) => new TextEncoder().encode(text);
		expect(decodeTextHead(encode("plain\ntext"))).toBe("plain\ntext");
		expect(decodeTextHead(encode("한글"))).toBe("한글");
		// "한" is three bytes: a head that stops after two shows none of it.
		expect(decodeTextHead(encode("a한").slice(0, 3))).toBe("a");
		expect(decodeTextHead(new Uint8Array([0x61, 0x00, 0x62]))).toBeUndefined();
		expect(decodeTextHead(new Uint8Array([0x61, 0xff, 0x62]))).toBeUndefined();
	});

	it("shows the first lines, and says when there is more", () => {
		const text = Array.from({ length: 8 }, (_, index) => `line ${index + 1}`).join("\r\n");
		expect(firstLines(text)).toEqual({
			lines: Array.from({ length: 6 }, (_, index) => `line ${index + 1}`).join("\n"),
			more: true,
		});
		expect(firstLines("one\ntwo\n\n\n")).toEqual({ lines: "one\ntwo", more: false });
		expect(firstLines("a\nb\nc", 2)).toEqual({ lines: "a\nb", more: true });
	});
});

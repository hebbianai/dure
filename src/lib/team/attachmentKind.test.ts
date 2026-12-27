import { describe, expect, it } from "vitest";
import { fileKindLabel, inlineImage, showsInline, textPreviewOf } from "@/lib/team/attachmentKind";

const b64 = (bytes: number[]) => btoa(String.fromCharCode(...bytes));
const PNG = b64([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13]);
const JPEG = b64([0xff, 0xd8, 0xff, 0xe0, 0, 16]);
const GIF = b64([0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 1, 0]);
const WEBP = b64([0x52, 0x49, 0x46, 0x46, 1, 2, 3, 4, 0x57, 0x45, 0x42, 0x50]);
const SVG = b64([...new TextEncoder().encode("<svg onload=alert(1)>")]);

describe("inline images", () => {
	it("shows only PNG, JPEG, GIF and WebP inline", () => {
		for (const mediaType of ["image/png", "image/jpeg", "image/gif", "image/webp"]) {
			expect(showsInline({ mediaType })).toBe(true);
		}
		for (const mediaType of ["image/svg+xml", "text/html", "application/pdf", "image/bmp"]) {
			expect(showsInline({ mediaType })).toBe(false);
		}
	});

	it("shows bytes only when they are what the stored type says", () => {
		expect(inlineImage({ mediaType: "image/png" }, PNG)).toEqual({ mime: "image/png", dataB64: PNG });
		expect(inlineImage({ mediaType: "image/jpeg" }, JPEG)?.mime).toBe("image/jpeg");
		expect(inlineImage({ mediaType: "image/gif" }, GIF)?.mime).toBe("image/gif");
		expect(inlineImage({ mediaType: "image/webp" }, WEBP)?.mime).toBe("image/webp");
		expect(inlineImage({ mediaType: "image/png" }, SVG)).toBeUndefined();
		expect(inlineImage({ mediaType: "image/png" }, JPEG)).toBeUndefined();
		expect(inlineImage({ mediaType: "image/svg+xml" }, SVG)).toBeUndefined();
		expect(inlineImage({ mediaType: "image/png" }, "%%%not base64")).toBeUndefined();
	});

	it("never takes a built-in name for an image type", () => {
		const BMP = b64([0x42, 0x4d, 1, 2, 3, 4]);
		for (const mediaType of ["constructor", "toString", "__proto__", "hasOwnProperty"]) {
			expect(showsInline({ mediaType }), mediaType).toBe(false);
			expect(inlineImage({ mediaType }, BMP), mediaType).toBeUndefined();
		}
	});
});

describe("a file's kind on its chip", () => {
	it("is its extension as people read it, and none without a short one", () => {
		expect(fileKindLabel("report.pdf")).toBe("PDF");
		expect(fileKindLabel("notes.v2.md")).toBe("MD");
		expect(fileKindLabel("Makefile")).toBeUndefined();
		expect(fileKindLabel(".env")).toBeUndefined();
		expect(fileKindLabel("archive.backup-old")).toBeUndefined();
	});
});

describe("a text file's first lines in its message", () => {
	const file = (name: string, mediaType = "text/plain", bytes = 120) => ({ name, mediaType, bytes });

	it("shows for what the host read as text, as Markdown, HTML, code or text by its name", () => {
		expect(textPreviewOf(file("notes.md"))).toBe("markdown");
		expect(textPreviewOf(file("page.html"))).toBe("html");
		expect(textPreviewOf(file("REPORT.HTM"))).toBe("html");
		expect(textPreviewOf(file("main.rs"))).toBe("code");
		expect(textPreviewOf(file("server.log"))).toBe("text");
		// SVG the host read as text is never classified as rendered HTML.
		expect(textPreviewOf(file("diagram.svg"))).not.toBe("html");
	});

	it("never shows for an empty file, or one the host did not read as text", () => {
		expect(textPreviewOf(file("empty.md", "text/plain", 0))).toBeUndefined();
		expect(textPreviewOf(file("notes.md", "application/octet-stream"))).toBeUndefined();
		expect(textPreviewOf(file("archive.zip", "application/zip"))).toBeUndefined();
		expect(textPreviewOf(file("photo.png", "image/png"))).toBeUndefined();
	});
});

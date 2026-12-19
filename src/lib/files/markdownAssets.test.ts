import { describe, expect, it } from "vitest";
import { resolveMarkdownAssetPath } from "@/lib/files/markdownAssets";

describe("resolveMarkdownAssetPath", () => {
	it("resolves references against the document's folder", () => {
		expect(resolveMarkdownAssetPath("/docs/gallery.md", "mockups/retro/type-dark.png")).toBe("/docs/mockups/retro/type-dark.png");
		expect(resolveMarkdownAssetPath("/docs/gallery.md", "./shot.png")).toBe("/docs/shot.png");
		expect(resolveMarkdownAssetPath("/docs/guide/intro.md", "../assets/./logo.svg")).toBe("/docs/assets/logo.svg");
		expect(resolveMarkdownAssetPath("/README.md", "../../logo.png")).toBe("/logo.png");
	});

	it("decodes the URL form of a path and drops its query and fragment", () => {
		expect(resolveMarkdownAssetPath("/docs/a.md", "my%20shots/one.png")).toBe("/docs/my shots/one.png");
		expect(resolveMarkdownAssetPath("/docs/a.md", "shot.png?raw=1#top")).toBe("/docs/shot.png");
		expect(resolveMarkdownAssetPath("/docs/a.md", "100%.png")).toBe("/docs/100%.png");
	});

	it("keeps absolute file paths", () => {
		expect(resolveMarkdownAssetPath("/docs/a.md", "/srv/media/shot.png")).toBe("/srv/media/shot.png");
	});

	it("leaves URLs, protocol-relative references and fragments to the webview", () => {
		for (const reference of ["https://example.com/a.png", "data:image/png;base64,AA", "mailto:a@example.com", "//cdn.example.com/a.png", "#section", "", "  "]) {
			expect(resolveMarkdownAssetPath("/docs/a.md", reference)).toBeUndefined();
		}
	});

	it("resolves Windows document paths with their own separator", () => {
		expect(resolveMarkdownAssetPath("C:\\Users\\dev\\notes\\a.md", "img/shot.png")).toBe("C:\\Users\\dev\\notes\\img\\shot.png");
		expect(resolveMarkdownAssetPath("C:\\Users\\dev\\notes\\a.md", "..\\shot.png")).toBe("C:\\Users\\dev\\shot.png");
		expect(resolveMarkdownAssetPath("C:\\notes\\a.md", "D:/media/shot.png")).toBe("D:\\media\\shot.png");
	});

	const onShare = [
		"\\\\server\\share\\x.png",
		"%5C%5Cserver%5Cshare%5Cx.png",
		"/\\server/share/x.png",
		"/%5Cserver/share/x.png",
		"/%2Fserver/share/x.png",
		"\\\\%3F\\UNC\\server\\share\\x.png",
		"%5C%3F%3F%5CUNC%5Cserver%5Cshare%5Cx.png",
		"\\\\.\\UNC\\server\\share\\x.png",
	];

	it.each([...onShare, "//server/share/x.png", "file://server/share/x.png"])("reads no image on another share: %s", (reference) => {
		for (const document of ["C:\\notes\\a.md", "\\\\?\\C:\\notes\\a.md", "\\\\server\\other\\a.md", "\\\\other\\share\\a.md"]) {
			expect(resolveMarkdownAssetPath(document, reference)).toBeUndefined();
		}
	});

	it("reads the images on the document's own share", () => {
		const document = "\\\\server\\share\\docs\\a.md";
		expect(resolveMarkdownAssetPath(document, "shots/x.png")).toBe("\\\\server\\share\\docs\\shots\\x.png");
		expect(resolveMarkdownAssetPath(document, "\\\\server\\share\\x.png")).toBe("\\\\server\\share\\x.png");
		expect(resolveMarkdownAssetPath(document, "/%5CServer/share/x.png")).toBe("\\\\Server\\share\\x.png");
		expect(resolveMarkdownAssetPath("\\\\?\\UNC\\server\\share\\a.md", "../../../other/data/x.png")).toBeUndefined();
		expect(resolveMarkdownAssetPath("\\\\?\\C:\\notes\\a.md", "x.png")).toBe("\\\\?\\C:\\notes\\x.png");
		expect(resolveMarkdownAssetPath("C:\\notes\\a.md", "%5C%5C%3F%5CC:%5Cnotes%5Cx.png")).toBe("\\\\?\\C:\\notes\\x.png");
	});

	it("keeps a remote home prefix for the remote shell to expand", () => {
		expect(resolveMarkdownAssetPath("~/notes/a.md", "img/shot.png")).toBe("~/notes/img/shot.png");
		expect(resolveMarkdownAssetPath("~/a.md", "../shared/shot.png")).toBe("~/../shared/shot.png");
	});
});

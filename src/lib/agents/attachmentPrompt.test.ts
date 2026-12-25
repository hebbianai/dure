import { describe, expect, it } from "vitest";
import {
	buildPromptWithAttachments,
	isShownImageFile,
	splitPromptAttachments,
} from "@/lib/agents/attachmentPrompt";

describe("which attached files show as thumbnails", () => {
	it("is the image types every client draws, by extension in any case", () => {
		for (const name of ["shot.png", "photo.JPG", "a.jpeg", "loop.gif", "x.webp"])
			expect(isShownImageFile(name), name).toBe(true);
		for (const name of ["build.log", "diagram.svg", "scan.heic", "png", ".png", "notes"])
			expect(isShownImageFile(name), name).toBe(false);
	});
});

describe("buildPromptWithAttachments", () => {
	it("returns the trimmed body untouched without attachments", () => {
		expect(buildPromptWithAttachments("  fix it  ", [])).toBe("fix it");
	});

	it("references each saved path after the body", () => {
		expect(
			buildPromptWithAttachments("look", ["/a/1.png", "/a/2.png"]),
		).toBe(
			"look\n\nRead the attached image 1 before starting: /a/1.png\n" +
				"Read the attached image 2 before starting: /a/2.png",
		);
	});

	it("sends references alone for an image-only message", () => {
		expect(buildPromptWithAttachments("   ", ["/a/1.png"])).toBe(
			"Read the attached image 1 before starting: /a/1.png",
		);
	});

	it("calls a file that is no image a file", () => {
		expect(
			buildPromptWithAttachments("why?", ["/a/0-shot.png", "/a/1-notes.txt"]),
		).toBe(
			"why?\n\nRead the attached image 1 before starting: /a/0-shot.png\n" +
				"Read the attached file 2 before starting: /a/1-notes.txt",
		);
	});
});

describe("splitPromptAttachments", () => {
	it("round-trips a built prompt back into body and references", () => {
		const prompt = buildPromptWithAttachments("look at this", [
			"/a/pasted-1-1.png",
			"/a/pasted-1-2.png",
		]);
		expect(splitPromptAttachments(prompt)).toEqual({
			body: "look at this",
			attachments: [
				{ path: "/a/pasted-1-1.png", fileName: "pasted-1-1.png" },
				{ path: "/a/pasted-1-2.png", fileName: "pasted-1-2.png" },
			],
		});
	});

	it("recovers an image-only message as an empty body", () => {
		expect(
			splitPromptAttachments(buildPromptWithAttachments("", ["/a/1.png"])),
		).toEqual({
			body: "",
			attachments: [{ path: "/a/1.png", fileName: "1.png" }],
		});
	});

	it("reads a file's reference, and one written when every file was an image", () => {
		const files = [
			{ path: "/a/0-build.log", fileName: "0-build.log" },
			{ path: "/a/1-report.pdf", fileName: "1-report.pdf" },
		];
		const paths = files.map(({ path }) => path);
		const built = buildPromptWithAttachments("see", paths);
		expect(built).not.toContain("image");
		expect(splitPromptAttachments(built)).toEqual({ body: "see", attachments: files });
		expect(
			splitPromptAttachments(built.replaceAll("attached file", "attached image")),
		).toEqual({ body: "see", attachments: files });
	});

	it("leaves messages without a trailing reference block untouched", () => {
		const text =
			"Read the attached image 1 before starting: /a/1.png\n\nactual question";
		expect(splitPromptAttachments(text)).toEqual({
			body: text,
			attachments: [],
		});
		expect(splitPromptAttachments("plain text")).toEqual({
			body: "plain text",
			attachments: [],
		});
	});

	it("round-trips Windows drive and UNC attachment paths with clean file names", () => {
		const prompt = buildPromptWithAttachments("look at this", [
			"C:\\Users\\a\\.dure\\chat-attachments\\s1\\shot.png",
			"\\\\server\\share\\.dure\\chat-attachments\\s1\\clip.webp",
		]);
		expect(splitPromptAttachments(prompt)).toEqual({
			body: "look at this",
			attachments: [
				{
					path: "C:\\Users\\a\\.dure\\chat-attachments\\s1\\shot.png",
					fileName: "shot.png",
				},
				{
					path: "\\\\server\\share\\.dure\\chat-attachments\\s1\\clip.webp",
					fileName: "clip.webp",
				},
			],
		});
	});
});

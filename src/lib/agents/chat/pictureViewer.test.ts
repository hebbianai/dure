import { describe, expect, it } from "vitest";
import { pictureFileName, pictureViewerKey } from "@/lib/agents/chat/pictureViewer";

const press = (key: string, modifiers: Partial<Record<"metaKey" | "ctrlKey" | "altKey" | "shiftKey", boolean>> = {}) => ({
	key,
	metaKey: false,
	ctrlKey: false,
	altKey: false,
	shiftKey: false,
	...modifiers,
});
const mac = { mac: true, textSelected: false };
const windows = { mac: false, textSelected: false };

describe("pictureViewerKey", () => {
	it("steps with Left and Right alone", () => {
		expect(pictureViewerKey(press("ArrowLeft"), mac)).toBe("previous");
		expect(pictureViewerKey(press("ArrowRight"), windows)).toBe("next");
		expect(pictureViewerKey(press("ArrowRight", { shiftKey: true }), mac)).toBeNull();
		expect(pictureViewerKey(press("ArrowLeft", { metaKey: true }), mac)).toBeNull();
	});

	it("saves and copies with the platform's command key", () => {
		expect(pictureViewerKey(press("s", { metaKey: true }), mac)).toBe("save");
		expect(pictureViewerKey(press("S", { ctrlKey: true }), windows)).toBe("save");
		expect(pictureViewerKey(press("c", { metaKey: true }), mac)).toBe("copy");
		expect(pictureViewerKey(press("c", { ctrlKey: true }), windows)).toBe("copy");
		expect(pictureViewerKey(press("s", { ctrlKey: true }), mac)).toBeNull();
		expect(pictureViewerKey(press("s", { metaKey: true }), windows)).toBeNull();
		expect(pictureViewerKey(press("s"), mac)).toBeNull();
	});

	it("leaves a copy to selected text", () => {
		expect(pictureViewerKey(press("c", { metaKey: true }), { mac: true, textSelected: true })).toBeNull();
		expect(pictureViewerKey(press("s", { metaKey: true }), { mac: true, textSelected: true })).toBe("save");
	});
});

describe("pictureFileName", () => {
	it("keeps the picture's own name and adds the extension its type has", () => {
		expect(pictureFileName({ fileName: "board.png" }, "image/png")).toBe("board.png");
		expect(pictureFileName({ fileName: "photo.JPEG" }, "image/jpeg")).toBe("photo.JPEG");
		expect(pictureFileName({ fileName: "board" }, "image/webp")).toBe("board.webp");
	});

	it("names a pasted picture by its token, any other as image", () => {
		expect(pictureFileName({ pasteId: 3 }, "image/png")).toBe("image-3.png");
		expect(pictureFileName({}, "image/jpeg")).toBe("image.jpg");
		expect(pictureFileName({ fileName: "  " }, "image/gif")).toBe("image.gif");
		expect(pictureFileName({}, "application/octet-stream")).toBe("image");
	});
});

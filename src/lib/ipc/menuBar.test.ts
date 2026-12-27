import { describe, expect, it } from "vitest";
import { menuBarRgba } from "@/lib/ipc/menuBar";

describe("menuBarRgba", () => {
	it("is the bytes in standard base64", () => {
		const bytes = new Uint8ClampedArray([0, 0, 0, 0, 255, 255, 255, 255, 180, 83, 9, 128]);
		expect(menuBarRgba(bytes)).toBe(Buffer.from(bytes).toString("base64"));
		expect(menuBarRgba(new Uint8Array([251, 255, 191]))).toBe("+/+/");
	});

	it("encodes a picture larger than one call can take", () => {
		const bytes = new Uint8ClampedArray(64 * 64 * 4 * 8).map((_, index) => index % 256);
		expect(menuBarRgba(bytes)).toBe(Buffer.from(bytes).toString("base64"));
	});
});

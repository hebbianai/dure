import { describe, expect, it } from "vitest";
import { composingKey } from "@/lib/ui/imeComposition";

describe("composingKey", () => {
	it("is the input method's while it composes, and for the key that ends it after compositionend", () => {
		expect(composingKey({ isComposing: true, keyCode: 13 })).toBe(true);
		// WebKit: the Enter or Escape that confirms or cancels a composition.
		expect(composingKey({ isComposing: false, keyCode: 229 })).toBe(true);
		expect(composingKey({ isComposing: false, keyCode: 13 })).toBe(false);
	});
});

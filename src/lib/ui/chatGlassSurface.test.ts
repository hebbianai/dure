import { describe, expect, it } from "vitest";
import { CHAT_GLASS_SURFACE } from "@/lib/ui/chatGlassSurface";

describe("chat glass surface", () => {
	it("lifts off the pane on the glass tokens instead of the app floor", () => {
		expect(CHAT_GLASS_SURFACE).toContain("bg-glass-chrome");
		expect(CHAT_GLASS_SURFACE).toContain("border-glass-hairline");
		expect(CHAT_GLASS_SURFACE).toContain("shadow-card");
		// The app floor is near-black in dark and sank the card under the pane.
		expect(CHAT_GLASS_SURFACE).not.toMatch(/\bbg-background\b/);
		// A button's raised tray at card size drops muted copy under 4.5:1.
		expect(CHAT_GLASS_SURFACE).not.toContain("glass-tray");
	});

	it("leaves geometry to each surface", () => {
		expect(CHAT_GLASS_SURFACE).not.toMatch(/\b(rounded|p[xy]?|m[xy]?)-/);
	});
});

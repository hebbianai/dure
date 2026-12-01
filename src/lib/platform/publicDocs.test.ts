import { describe, expect, it } from "vitest";
import { publicDocsSectionUrl, publicDocsUrl } from "@/lib/platform/publicDocs";

describe("publicDocsUrl", () => {
	it("opens the page in the reader's docs language, English otherwise", () => {
		expect(publicDocsUrl("ja", "privacy-and-telemetry")).toBe(
			"https://docs.dureai.dev/jp/privacy-and-telemetry",
		);
		expect(publicDocsUrl("zh", "privacy-and-telemetry")).toBe(
			"https://docs.dureai.dev/cn/privacy-and-telemetry",
		);
		expect(publicDocsUrl("pt", "privacy-and-telemetry")).toBe(
			"https://docs.dureai.dev/en/privacy-and-telemetry",
		);
	});
});

describe("publicDocsSectionUrl", () => {
	it("jumps to the heading's anchor in that language", () => {
		expect(publicDocsSectionUrl("en", "update-a-backend")).toBe(
			"https://docs.dureai.dev/en/cli-and-automation#update-a-backend",
		);
		expect(publicDocsSectionUrl("es", "update-a-backend")).toBe(
			"https://docs.dureai.dev/en/cli-and-automation#update-a-backend",
		);
		const korean = new URL(publicDocsSectionUrl("ko", "update-a-backend"));
		expect(korean.pathname).toBe("/ko/cli-and-automation");
		expect(decodeURIComponent(korean.hash)).toBe("#백엔드-업데이트");
	});
});

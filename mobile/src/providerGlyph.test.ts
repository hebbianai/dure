import { describe, expect, it } from "vitest";
import { PROVIDER_IDS } from "@/lib/agents/providerCatalog";
import { providerGlyph } from "./providerGlyph";

describe("phone provider marks", () => {
	it("keeps every catalog identity, including OpenClaude, through legacy alias normalization", () => {
		for (const provider of PROVIDER_IDS) {
			const mark = providerGlyph(` ${provider.toUpperCase()} `);
			expect(mark.dataset.provider, provider).toBe(provider);
			expect(mark.classList.contains("provider-glyph"), provider).toBe(true);
		}
	});

	it("still recognizes legacy provider aliases", () => {
		expect(providerGlyph("claude-code").dataset.provider).toBe("claude");
		expect(providerGlyph("codex-cli").dataset.provider).toBe("codex");
	});
});

// @vitest-environment jsdom
// Shared rendering paths keep provider identity separate from badge surfaces.

import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { ProviderBadge, ProviderGlyph } from "@/components/agents/ProviderLogo";
import { PROVIDER_IDS } from "@/lib/agents/providers";
import { providerGlyph, providerGlyphProbe } from "@/lib/menuBar/menuBarPictures";
import type { Provider } from "@/types";

/** Classes that apply a provider-specific brand tint. */
const BRAND = /agent-(claude|codex|kimi)-(icon|fill)/;

afterEach(cleanup);

describe("provider icons", () => {
	it("renders Pi as a shared inline glyph without its background tile", () => {
		const { container } = render(<ProviderGlyph provider="pi" />);
		expect(container.querySelector("img")).toBeNull();
		const glyph = container.querySelector("svg");
		expect(glyph).toBeTruthy();
		expect(glyph?.querySelector("rect")).toBeNull();
		expect(glyph?.getAttribute("class") ?? "").toContain("provider-glyph");
	});

	it("gives every provider the shared palette without desaturating image marks", () => {
		for (const provider of PROVIDER_IDS) {
			const { container } = render(<ProviderGlyph provider={provider} />);
			const glyph = container.querySelector("svg, img");
			expect(glyph, provider).toBeTruthy();
			expect(glyph?.getAttribute("class") ?? "", provider).toContain(
				"provider-glyph",
			);
			expect(glyph?.getAttribute("class") ?? "", provider).not.toContain(
				"grayscale",
			);
			cleanup();
		}
	});

	// Badge surfaces can retain tint independently of their glyphs.
	it("does not apply brand tint to badge borders or backgrounds", () => {
		for (const provider of PROVIDER_IDS) {
			const { container } = render(<ProviderBadge provider={provider} />);
			const box = container.firstElementChild;
			expect(box, provider).toBeTruthy();
			expect(box?.getAttribute("class") ?? "", provider).not.toMatch(BRAND);
			cleanup();
		}
	});

	// Hardcoded SVG paint would survive changes to the surrounding classes.
	it("uses currentColor instead of hardcoded inline SVG paint", () => {
		for (const provider of PROVIDER_IDS) {
			const { container } = render(<ProviderGlyph provider={provider} />);
			for (const el of container.querySelectorAll("svg *, svg")) {
				for (const attr of ["fill", "stroke"]) {
					const value = el.getAttribute(attr);
					if (value === null) continue;
					expect(
						["currentColor", "none"],
						`${provider} ${el.tagName}[${attr}]`,
					).toContain(value);
				}
			}
			cleanup();
		}
	});

	// A caller can size the mark without replacing its provider identity.
	it("keeps palette identity when callers inherit a title tone", () => {
		for (const provider of PROVIDER_IDS) {
			const { container } = render(
				<ProviderGlyph
					provider={provider}
					className="size-full text-inherit"
				/>,
			);
			const glyph = container.querySelector("svg, img");
			expect(glyph?.getAttribute("data-provider"), provider).toBe(provider);
			cleanup();
		}
	});

	// The menu bar draws provider marks on a canvas in the colours the
	// stylesheet gives this markup, read off a copy of it (#3098).
	it("is the markup the menu bar reads its colours off", () => {
		const painted = (element: Element) => ({
			tag: element.tagName.toLowerCase(),
			provider: element.getAttribute("data-provider"),
			glyph: (element.getAttribute("class") ?? "").split(/\s+/).includes("provider-glyph"),
			attributes: ["viewBox", "fill", "fill-rule", "aria-hidden"].map((name) => element.getAttribute(name)),
			paths: [...element.querySelectorAll("path")].map((path) =>
				["d", "fill", "stroke", "stroke-width", "stroke-linejoin"].map((name) => path.getAttribute(name)),
			),
		});
		for (const provider of [...PROVIDER_IDS, "unknown-provider"]) {
			const { container } = render(<ProviderGlyph provider={provider as Provider} />);
			const shown = container.querySelector(".provider-glyph");
			const probe = providerGlyphProbe(document, providerGlyph(provider));
			// An image keeps its own colours: there is nothing to read.
			if (!(shown instanceof SVGElement)) expect(probe, provider).toBeUndefined();
			else expect(probe && painted(probe), provider).toEqual(painted(shown));
			cleanup();
		}
	});
});

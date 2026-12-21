import { agentLogoUrl } from "@/lib/agents/agentLogos";
import { providerGlyphShape } from "@/lib/agents/providerGlyphs";
import "@/lib/agents/providerGlyphs.css";
import iconTerminal from "./assets/icon-command.svg";
import { element, glyph } from "./dom";
import { agentKind } from "./sessionRows";

/** Render the same provider identity and geometry as the desktop. */
export function providerGlyph(provider: string): SVGSVGElement | HTMLElement {
	const normalized = provider.trim().toLowerCase();
	const known = agentKind(normalized);
	// Catalog marks win over legacy aliases (OpenClaude is not Claude).
	const id =
		providerGlyphShape(normalized) || agentLogoUrl(normalized)
			? normalized
			: known === "other"
				? normalized
				: known;
	const className = `provider-glyph session-row__provider session-row__provider--${id}`;
	const shape = providerGlyphShape(id);
	if (shape) {
		const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
		svg.setAttribute("viewBox", shape.viewBox);
		svg.setAttribute("fill", "currentColor");
		svg.setAttribute("fill-rule", "evenodd");
		svg.setAttribute("class", className);
		svg.setAttribute("data-provider", id);
		svg.setAttribute("aria-hidden", "true");
		for (const d of shape.paths) {
			const path = document.createElementNS(svg.namespaceURI, "path");
			path.setAttribute("d", d);
			svg.append(path);
		}
		return svg;
	}
	const logo = agentLogoUrl(id);
	if (logo) {
		const img = element("img", className);
		img.src = logo;
		img.dataset.provider = id;
		img.alt = "";
		return img;
	}
	return glyph(iconTerminal, 18, className);
}

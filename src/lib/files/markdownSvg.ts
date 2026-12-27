const SVG_NAMESPACE = "http://www.w3.org/2000/svg";
const MAX_BYTES = 512 * 1024;

function embedded(reference: string) {
	return /^(?:#|data:)/i.test(reference.trim());
}

function needsExternalCssResource(value: string) {
	// CSS identifiers (including url and @import) can contain escapes.
	const css = value.replace(/\/\*[\s\S]*?(?:\*\/|$)/g, "").replace(
		/\\(?:([\da-f]{1,6})\s?|(.))/gi,
		(_, hex, char) => hex ? String.fromCodePoint(Math.min(Number.parseInt(hex, 16), 0x10ffff)) : char,
	);
	// @import can also take a quoted string without url().
	for (const match of css.matchAll(/(?:\burl\s*\((?:\s*["'])?|@import\s*["'])\s*([^\s"')]+)/gi)) {
		if (!embedded(match[1])) return true;
	}
	return false;
}

function needsExternalResource(doc: Document) {
	for (const node of doc.childNodes) {
		if (node.nodeType !== Node.PROCESSING_INSTRUCTION_NODE || node.nodeName !== "xml-stylesheet") continue;
		const href = node.nodeValue?.match(/\bhref\s*=\s*["']([^"']*)/i);
		if (href && !embedded(href[1])) return true;
	}
	for (const element of doc.querySelectorAll("*")) {
		for (const { localName, value } of element.attributes) {
			// localName also covers xlink:href.
			if (/^(href|src)$/i.test(localName)) {
				if (!embedded(value)) return true;
			} else if (needsExternalCssResource(value)) return true;
		}
		if (element.localName === "style" && needsExternalCssResource(element.textContent ?? "")) return true;
	}
	return false;
}

/** Leave intrinsic dimensions to the image decoder. A viewBox alone gives
 * the browser an aspect ratio but no upper bound on the displayed size. */
function viewBoxWidth(root: Element) {
	const style = root instanceof SVGElement ? root.style : undefined;
	for (const dimension of ["width", "height"]) {
		const size = style?.getPropertyValue(dimension) || root.getAttribute(dimension)?.trim();
		if (size && size !== "auto" && !size.endsWith("%")) return;
	}
	const box = root.getAttribute("viewBox")?.trim().split(/[\s,]+/).map(Number);
	if (box?.length === 4 && box.every(Number.isFinite) && box[2] > 0 && box[3] > 0) return box[2];
}

/** This checks completeness, not safety. Keep the original bytes in an
 * image resource; never mount the parsed document in the page. */
export function markdownSvg(source: string) {
	if (source.length > MAX_BYTES || new TextEncoder().encode(source).length > MAX_BYTES) return;
	const doc = new DOMParser().parseFromString(source, "image/svg+xml");
	const root = doc.documentElement;
	if (root.localName !== "svg" || root.namespaceURI !== SVG_NAMESPACE || doc.querySelector("parsererror")) return;
	if (needsExternalResource(doc)) return;
	const title = Array.from(root.children).find(
		(child) => child.localName === "title" && child.namespaceURI === SVG_NAMESPACE,
	);
	return {
		src: `data:image/svg+xml;charset=utf-8,${encodeURIComponent(source)}`,
		title: title?.textContent?.trim(),
		width: viewBoxWidth(root),
	};
}

// @vitest-environment jsdom

import { describe, expect, it, vi } from "vitest";
import { markdownSvg } from "@/lib/files/markdownSvg";

const svg = (body: string) => `<svg xmlns="http://www.w3.org/2000/svg">${body}</svg>`;

describe("markdownSvg", () => {
	it("declines entity declarations before invoking the XML parser", () => {
		const parse = vi.spyOn(DOMParser.prototype, "parseFromString");
		try {
			const source = `<!DOCTYPE svg [<!ENTITY name "A">]>${svg("<title>&name;</title>")}`;
			const result = markdownSvg(source);
			expect(parse).not.toHaveBeenCalled();
			expect(result).toBeUndefined();
		} finally {
			parse.mockRestore();
		}
	});

	it.each(["ISO-8859-1", "UTF-16"])("declines an XML declaration specifying %s", (encoding) => {
		expect(markdownSvg(`<?xml version="1.0" encoding = '${encoding}'?>${svg("<title>서울</title>")}`)).toBeUndefined();
	});

	it.each([
		'<a href="https://example.org/"/>',
		'<a xmlns:xlink="http://www.w3.org/1999/xlink" xlink:href="../guide"/>',
		'<foreignObject><a xmlns="http://www.w3.org/1999/xhtml" href="https://example.org/">Go</a></foreignObject>',
	])("accepts inert links in UTF-8 diagrams: %s", (link) => {
		expect(markdownSvg(`<?xml version="1.0" encoding="utf-8"?>${svg(link)}`)).toBeDefined();
	});

	it.each([
		'<style>@import/**/url(a.css);</style>',
		'<style>text::after { content: "/*" } path { fill: url(a.svg#b) }</style>',
		"<style>g { font-family: '/*'; background: image-set('a.png' 1x) }</style>",
		'<style>g { background: image-set("a.png" 1x) }</style>',
		'<style>g { background: image-set("#a" 1x, "b.png" 2x) }</style>',
		'<style>@font-face { src: src("font.woff") }</style>',
		'<foreignObject><img srcset="data:image/png;base64,AAAA 1x, photo.png 2x"/></foreignObject>',
		'<foreignObject><video poster="cover.png"/></foreignObject>',
		'<foreignObject><object data="chart.svg"/></foreignObject>',
	])("keeps code for a missing CSS or foreignObject resource: %s", (body) => {
		expect(markdownSvg(svg(body))).toBeUndefined();
	});

	it("preserves inline srcset candidates, CSS data URLs and local fragments beside links", () => {
		expect(markdownSvg(svg(`
			<a href="/manual"><path fill="url(#paint)"/></a>
			<style>g { background: image-set("data:image/png;base64,AAAA" 1x, "#local" 2x) }</style>
			<foreignObject><img srcset="data:image/png;base64,AAAA 1x, #local 2x"/></foreignObject>`))).toBeDefined();
	});

	it.each([
		"<svg/>",
		'<svg xmlns="urn:another"/>',
		'<g xmlns="http://www.w3.org/2000/svg"/>',
		svg("<g>"),
		svg("") + svg(""),
	])("requires one complete SVG document: %s", (xml) => {
		expect(markdownSvg(xml)).toBeUndefined();
	});

	it("counts UTF-8 bytes before parsing, including exactly 512 KiB", () => {
		const body = " ".repeat(512 * 1024 - svg("").length - 2);
		expect(markdownSvg(svg(`${body}é`))).toBeDefined();
		expect(markdownSvg(svg(`${body}界`))).toBeUndefined();
	});

	it("uses the viewBox when percentage dimensions supply no intrinsic size", () => {
		const source = '<svg xmlns="http://www.w3.org/2000/svg" width="100%" viewBox="0,0,90,30"/>';
		expect(markdownSvg(source)?.width).toBe(90);
	});

	it("does not enlarge a diagram with an intrinsic width in its style", () => {
		const source = '<svg xmlns="http://www.w3.org/2000/svg" style="width: 40px" viewBox="0 0 400 200"/>';
		expect(markdownSvg(source)).toMatchObject({ width: undefined });
	});

	it.each([
		'<use xmlns:xlink="http://www.w3.org/1999/xlink" xlink:href="sprite.svg#a"/>',
		'<image href="  //example.org/file"/>',
		'<foreignObject><img src="../logo.png"/></foreignObject>',
		'<path fill="url(#local)" stroke="url( &#x27;paint.svg#id&#x27; )"/>',
		'<g style="filter:URL(https://example.org/f)"/>',
		'<style>g { fill: url(#ok); stroke: url(/stroke) }</style>',
		'<style>@import "theme.css";</style>',
		"<style>@import/**/'theme.css';</style>",
		"<style>@import url('theme.css');</style>",
		'<style>path { fill: u\\72l(paint.svg) }</style>',
		'<style>@\\69mport "theme.css";</style>',
	])("declines a diagram that needs another resource: %s", (body) => {
		expect(markdownSvg(svg(body))).toBeUndefined();
	});

	it("also checks XML stylesheet instructions outside the root", () => {
		expect(markdownSvg(`<?xml-stylesheet href="external.css"?>${svg("")}`)).toBeUndefined();
	});

	it("keeps fragments, embedded data and literal text", () => {
		expect(markdownSvg(svg(`
			<style>@import "data:text/css,g{}"; path { fill: url('#paint') }</style>
			<image href="data:image/png;base64,AAAA"/><use href="#node"/>
			<path stroke="url( #color )"/><text>url(example)</text>`))).toBeDefined();
	});
});

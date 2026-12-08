import { describe, expect, it } from "vitest";
import vectors from "../../../crates/dure-app/team/testdata/content-v1.json";
import {
	type ContentBlock,
	isAllowedLink,
	parseMessageContent,
} from "@/lib/team/messageContent";

describe("parseMessageContent", () => {
	it.each(vectors.cases.map((row) => [row.name, row] as const))(
		"%s",
		(_name, row) => {
			expect(parseMessageContent(row.body)).toEqual(row.blocks);
		},
	);

	it("never produces a link outside the allowed schemes", () => {
		const links = (blocks: ContentBlock[]): string[] =>
			JSON.stringify(blocks)
				.match(/"href":"[^"]*"/g)
				?.map((match) => JSON.parse(`{${match}}`).href) ?? [];
		for (const row of vectors.cases) {
			for (const href of links(parseMessageContent(row.body))) {
				expect(isAllowedLink(href), `${row.name}: ${href}`).toBe(true);
				expect(href).toMatch(/^(?:https?:\/\/|mailto:)/i);
			}
		}
	});

	it("reads a body full of openers and unclosed markers in one pass", () => {
		const size = 16 * 1024;
		for (const unit of [
			"*a ",
			"_a ",
			"**a ",
			"[a",
			"`a",
			"@ ",
			"](",
			"h",
			"x)",
			// Near-links: each place reads up to a link's length, no further.
			"(mailto:x",
			"(http:///",
			"[a](https://x(",
		]) {
			const body = unit.repeat(Math.ceil(size / unit.length)).slice(0, size);
			const started = performance.now();
			parseMessageContent(body);
			expect(performance.now() - started, unit).toBeLessThan(100);
		}
	});
});

describe("isAllowedLink", () => {
	it.each([
		["https://example.com", true],
		["HTTP://EXAMPLE.COM/a", true],
		["mailto:mina@example.com", true],
		["mailto:nobody", false],
		["https://", false],
		["javascript:alert(1)", false],
		["data:text/html,hi", false],
		["file:///etc/passwd", false],
		["//example.com", false],
		["ftp://example.com", false],
	])("%s → %s", (href, allowed) => {
		expect(isAllowedLink(href)).toBe(allowed);
	});
});

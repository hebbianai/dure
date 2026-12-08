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
		// Relative, not a fixed budget, so a slow machine does not fail it: a
		// body four times longer takes about four times as long when it is
		// read in one pass, and sixteen times as long when it is not.
		const median = (body: string) => {
			const runs = [0, 1, 2].map(() => {
				const started = performance.now();
				parseMessageContent(body);
				return performance.now() - started;
			});
			return runs.sort((a, b) => a - b)[1];
		};
		const of = (unit: string, size: number) =>
			unit.repeat(Math.ceil(size / unit.length)).slice(0, size);
		// And no body of openers costs many times what ordinary prose does.
		const prose = median(of("The release build is green on every platform. ", 32 * 1024));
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
			// Near-links: each place reads up to a link's length, no further,
			// and a bracketed address ends at the next link's bracket.
			"(mailto:x",
			"(http:///",
			"[a](https://x(",
			"[a](",
			"[a](x(",
		]) {
			const short = median(of(unit, 8 * 1024));
			const long = median(of(unit, 32 * 1024));
			expect(long, unit).toBeLessThan(8 * short + 10);
			expect(long, unit).toBeLessThan(25 * prose + 15);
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

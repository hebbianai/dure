import { describe, expect, it } from "vitest";
import { linkAddress } from "@/lib/ui/linkAddress";

describe("linkAddress", () => {
	it.each([
		["https://example.com/notes?a=1#top", "https://example.com/notes?a=1#top"],
		["https://example.com/", "https://example.com"],
		["mailto:mina@example.com", "mailto:mina@example.com"],
		["not an address", "not an address"],
	])("shows a short address whole: %s", (address, shown) => {
		expect(linkAddress(address)).toBe(shown);
	});

	it("shortens a long path in its middle", () => {
		const shown = linkAddress("https://example.com/teams/platform/notes/2026/december/account-move.html");
		expect(shown).toBe("https://example.com/teams/platform/…ccount-move.html");
		expect(shown).toHaveLength(52);
	});

	it("keeps a long host whole", () => {
		const host = `${"accounts.".repeat(8)}example.com`;
		expect(linkAddress(`https://${host}/sign-in/with/a/long/path`)).toBe(`https://${host}/sign-in…ng/path`);
	});

	it("shows the host the browser goes to, not a name before it", () => {
		expect(linkAddress("https://example.com@elsewhere.test/a")).toBe("https://elsewhere.test/a");
	});
});

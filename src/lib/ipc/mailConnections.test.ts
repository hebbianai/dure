import { describe, expect, it } from "vitest";
import { mailError, parseCustomAppAddress } from "./mailConnections";

describe("custom MCP addresses", () => {
	it("previews the same canonical host and address used for sign-in", () => {
		expect(parseCustomAppAddress(" HTTPS://Docs.Example:443/a/../Mcp?q=1 ")).toEqual({
			address: "https://docs.example/Mcp?q=1", host: "docs.example",
		});
		expect(parseCustomAppAddress("https://Docs.Example:8443")?.host).toBe("docs.example:8443");
		for (const value of ["", "http://docs.example", "https:docs.example", "https://@docs.example",
			"https://user:p@docs.example", "https://example.org/#", "https://x\ny.org", `https://example.org/${"a".repeat(500)}`,
			...["localhost", "a.localhost.", "a.local", "a.INTERNAL", "127.1", "2130706433", "[::1]", "8.8.8.8"].map(host => `https://${host}`)]) {
			expect(parseCustomAppAddress(value)).toBeNull();
		}
	});

	it("translates only known refusal codes", () => {
		expect(mailError("custom_invalid_address")).toBe("settings.custom.invalid");
		expect(mailError("custom_no_self_registration")).toBe("settings.custom.registration");
		expect(mailError("custom_no_tools")).toBe("settings.custom.noTools");
		expect(mailError("custom_no_read_only_tools")).toBe("settings.custom.noTools");
		expect(mailError("custom_no_read_only_tools: secret")).toBe("settings.apps.unavailable");
	});
});

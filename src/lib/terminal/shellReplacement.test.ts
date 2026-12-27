import { expect, it } from "vitest";
import { shellReplacementDigest } from "@/lib/terminal/shellReplacement";

// It names Sessions that exist: another value for the same parts would start
// a second shell for one that is there.
it("gives the same parts the same digest in every release", async () => {
	expect(await shellReplacementDigest(["shell-replacement", "/Users/me/한글"])).toBe("5c53ba46427d7492b5a5a666cddbe691");
});

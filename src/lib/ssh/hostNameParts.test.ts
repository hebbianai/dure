import { describe, expect, it } from "vitest";
import { hostNameEnd, hostNameParts } from "@/lib/ssh/hostNameParts";

describe("hostNameParts", () => {
	it.each([
		["two parts stay together", "example.com", ["example.com"]],
		["three parts end a line after the first", "gate.example.com", ["gate.", "example.com"]],
		[
			"five parts end a line after each but the last two",
			"a.b-1.eu-west-1.example.com",
			["a.", "b-1.", "eu-west-1.", "example.com"],
		],
		["an IP address breaks into halves", "192.168.100.200", ["192.", "168.", "100.200"]],
		["a name without dots is one part", "staging-with-a-long-name", ["staging-with-a-long-name"]],
		[
			"a very long part stays one part",
			`${"x".repeat(60)}-${"y".repeat(60)}.example.com`,
			[`${"x".repeat(60)}-${"y".repeat(60)}.`, "example.com"],
		],
		["a dot at the very end belongs to the last part", "gate.example.com.", ["gate.", "example.com."]],
		[
			"a sentence breaks at its spaces, and the name in it as it does alone",
			"Remove 'a.example.com'? Its files stay.",
			["Remove", " ", "'a.", "example.com'?", " ", "Its", " ", "files", " ", "stay."],
		],
	])("%s", (_, text, parts) => {
		expect(hostNameParts(text)).toEqual(parts);
		expect(hostNameParts(text).join("")).toBe(text);
	});
});

describe("hostNameEnd", () => {
	it.each([
		["example.com", ["exampl", "e.com", ""]],
		["db.internal", ["d", "b.i", "nternal"]],
		// The hyphen stays a place to break.
		["build-a.com", ["build-", "a.com", ""]],
		["eu-west-1.", ["eu-west-1.", "", ""]],
		["gate", ["gate", "", ""]],
		["box🚀.internal", ["box", "🚀.i", "nternal"]],
	])("holds the letters around the last dot of %s together", (part, pieces) => {
		expect(hostNameEnd(part)).toEqual(pieces);
	});
});

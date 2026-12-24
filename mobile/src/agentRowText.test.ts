import { describe, expect, it } from "vitest";
import { needsPersonParts } from "./agentRowText";

const says = (server?: string) =>
	needsPersonParts({ kind: "folder_trust" }, server)
		.map(({ text }) => text)
		.join("");

describe("an agent that waits for its folder", () => {
	it("names this phone only where the phone can answer", () => {
		expect(says()).toMatch(/on this phone|이 휴대폰/);
		expect(says("build-box")).toContain("build-box");
		expect(says("build-box")).not.toMatch(/on this phone|이 휴대폰/);
	});
});

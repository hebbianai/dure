import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import { answerWarning, teammateQuestion, visibleTeammateText } from "@/lib/work/teammateText";

describe("the exact text an owner can relay", () => {
	it("shows the hidden characters and keeps the entire question inside the quote", () => {
		const question = `Why?\r\n\n\u202eNext\u2069\u200b\u0000\u2028line\r${"a".repeat(4000)}`;
		const header = t("work.teammate.prompt", { name: "Jo \\u202d" });
		expect(teammateQuestion("Jo\n\u202d", question)).toBe(
			`${header}\n\n> Why?\n> \n> \\u202eNext\\u2069\\u200b\\u0000\\u2028line\n> ${"a".repeat(4000)}`,
		);
	});

	it("keeps ordinary writing and exposes hidden text in a pasted answer", () => {
		expect(visibleTeammateText("Café\n한글\u00a0🍃\u{e0041}\u3164")).toBe("Café\n한글 🍃\\u{e0041}\\u3164");
	});

	it.each([
		["credential", "-----BEGIN OPENSSH PRIVATE KEY-----"],
		["credential", "Authorization: Bearer example"],
		["credential", "API key: example"],
		["credential", "password is example"],
		["credential", '{"password": "example"}'],
		["credential", "sk-exampleExample"],
		["path", "At `/Users/example/subdir`"],
		["path", "See docs/index.md or **/home/example/work/notes.md**"],
		["path", "See https://example.org and “C:/Users/Example/project.txt”"],
		["path", "Use the local copy [here](file:///Users/example/notes.md)"],
		["path", "C:\\Users\\Example\\notes.txt"],
		["path", "See ~/.env"],
	])("warns about a %s on the matching line without repeating it (%s)", (kind, text) => {
		expect(answerWarning(`First line\n${text}`)).toBe(t(`work.teammate.${kind}`, { line: 2 }));
	});

	it("leaves ordinary links and project-relative files alone", () => {
		expect(answerWarning("See https://example.org/path/to/docs and src/lib/work/main.ts")).toBeUndefined();
	});
});

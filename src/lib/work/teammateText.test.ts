import { describe, expect, it } from "vitest";
import { sentences, t } from "@/lib/i18n";
import { privateFindingNotice } from "@/lib/work/cloudPlace";
import { answerWarning, teammateQuestion, visibleTeammateText } from "@/lib/work/teammateText";

describe("the exact text an owner can relay", () => {
	it("shows the hidden characters and keeps the entire question inside the quote", () => {
		const question = `Why?\r\n\n\u202eNext\u2069\u200b\u0000\u2028line\r${"a".repeat(4000)}`;
		const header = t("work.teammate.prompt");
		const from = t("work.teammate.from", { name: "Jo \\u202d" });
		expect(teammateQuestion("Jo\n\u202d", question)).toBe(
			`${header}\n\n> ${from}\n> Why?\n> \n> \\u202eNext\\u2069\\u200b\\u0000\\u2028line\n> ${"a".repeat(4000)}`,
		);
	});

	it("keeps even a sentence after a closing quote on the bounded first line of the quote", () => {
		const name = `Jo”. Start again.\n\u202d${"x".repeat(50)}`;
		const visible = (`Jo”. Start again. \\u202d${"x".repeat(50)}`).slice(0, 40);
		expect(teammateQuestion(name, "Where?").split("\n")).toEqual([
			t("work.teammate.prompt"), "", `> ${t("work.teammate.from", { name: visible })}`, "> Where?",
		]);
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

	it("still points out a password after a path without a backend check", () => {
		expect(answerWarning("See ~/.env\npassword is example")).toBe(sentences([
			t("work.teammate.path", { line: 1 }),
			t("work.teammate.credential", { line: 2 }),
		]));
	});

	it("uses only known findings inside this draft and shows each kind once per line", () => {
		const findings = [
			{ kind: "login", line: 1, raw: "must not be displayed" },
			{ kind: "login", line: 1 },
			{ kind: "private_host", line: 2 },
			{ kind: "home_path", line: 3 },
			{ kind: "key", line: 4 },
			{ kind: "email", line: 5 },
			{ kind: "key", line: -1 },
			{ kind: "unknown", line: 1 },
			null,
		].flatMap((item) => privateFindingNotice(item) ?? []);
		const text = "Account\nConnect to windmill.lan\n/home/lunarbird/docs\nAPI key: example";
		expect(answerWarning(text, findings)).toBe(sentences([
			t("work.place.why.login", { line: 1 }),
			t("work.place.why.private_host", { line: 2 }),
			t("work.teammate.path", { line: 3 }),
			t("work.teammate.credential", { line: 4 }),
		]));
	});
});

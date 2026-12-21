import { afterEach, describe, expect, it, vi } from "vitest";
import vectors from "../../crates/dure-app/team/testdata/content-v1.json";
import { isAllowedLink } from "@/lib/team/messageContent";
import { messageRow, onMessageLinks } from "./chatMessageRow";
import {
	DEFAULT_SETTINGS_PREFERENCES,
	saveSettingsPreferences,
} from "./settingsPreferences";

const copyText = async () => true;
const row = (role: "user" | "agent", text: string, truncated = false) =>
	messageRow(role, text, truncated, copyText);
const phoneIn = (language: "en" | "ko") =>
	saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });

afterEach(() => localStorage.clear());

// line-breaking.css wraps a message's words by their own language where the
// phone's would wrap them wrong (#1521).
describe("messageRow", () => {
	it("gives Korean words their language on an English phone", () => {
		phoneIn("en");
		expect(
			row("user", "설정 화면을 고쳐 줘")
				.querySelector(".chat__p")
				?.getAttribute("lang"),
		).toBe("ko");
		expect(
			row("agent", "設定画面を直しました。").querySelector("[lang]"),
		).toBeNull();
	});

	it("gives Japanese and Chinese words theirs on a Korean phone", () => {
		phoneIn("ko");
		expect(
			row("agent", "設定画面を直しました。")
				.querySelector(".chat__p")
				?.getAttribute("lang"),
		).toBe("ja");
		expect(
			row("agent", "- 已修复设置页面。")
				.querySelector("ul")
				?.getAttribute("lang"),
		).toBe("zh");
		expect(
			row("user", "설정 화면을 고쳐 줘").querySelector("[lang]"),
		).toBeNull();
	});

	it("leaves the bubble's code and notes in the phone's language", () => {
		phoneIn("ko");
		const tagged = row(
			"agent",
			"設定画面を直しました。\n\n```\npnpm test\n```",
			true,
		);
		expect(tagged.querySelector(".chat__p")?.getAttribute("lang")).toBe("ja");
		expect(tagged.querySelector(".chat__bubble")?.hasAttribute("lang")).toBe(
			false,
		);
		expect(
			tagged.querySelector(".chat__code-block")?.closest("[lang]"),
		).toBeNull();
		expect(
			tagged.querySelector(".chat__truncated")?.closest("[lang]"),
		).toBeNull();
	});
});

/** What a message may draw: never a tag that runs, loads or navigates. */
const DRAWN = new Set([
	"DIV", "P", "BR", "SPAN", "STRONG", "EM", "DEL", "CODE", "PRE", "BUTTON", "BLOCKQUOTE", "UL", "OL", "LI",
	"H1", "H2", "H3", "H4", "H5", "H6", "HR", "TABLE", "THEAD", "TBODY", "TR", "TH", "TD", "svg", "path", "IMG",
]);

// The phone reads a message with the one parser the desktop does (#3014):
// its shared vectors, hostile ones among them, draw as text on the phone too.
describe("an agent's message on the phone", () => {
	it.each(vectors.cases.map((vector) => [vector.name, vector] as const))("draws %s as text only", (_name, vector) => {
		const drawn = row("agent", vector.body);
		for (const node of drawn.querySelectorAll("*")) {
			expect(DRAWN.has(node.tagName), node.tagName).toBe(true);
			for (const { name } of node.attributes) {
				expect(name.startsWith("on") || name === "href" || name === "src" && node.tagName !== "IMG", name).toBe(false);
			}
			const link = node.getAttribute("data-message-link");
			if (link !== null) {
				expect(isAllowedLink(link)).toBe(true);
				expect(link).toMatch(/^https?:\/\//i);
			}
		}
		// Only the copy buttons' own pictures are images.
		for (const image of drawn.querySelectorAll("img")) expect(image.closest(".chat__code-copy")).not.toBeNull();
	});

	it("draws headings, a list, a command to copy, a table that scrolls and a rule", () => {
		const fence = "```";
		const drawn = row(
			"agent",
			[
				"## Sign-in needed",
				"1. Open Terminal.",
				"2. Paste this:",
				"",
				`${fence}sh`,
				"gh auth login",
				fence,
				"",
				"| Step | State |",
				"| --- | ---: |",
				"| Sign | ~~done~~ |",
				"",
				"---",
			].join("\n"),
		);
		expect(drawn.querySelector("h2.chat__heading")?.textContent).toBe("Sign-in needed");
		expect([...drawn.querySelectorAll("ol > li")].map((item) => item.textContent)).toEqual(["Open Terminal.", "Paste this:"]);
		expect(drawn.querySelector(".chat__code-block code")?.textContent).toBe("gh auth login");
		expect(drawn.querySelector(".chat__code-copy")).not.toBeNull();
		const state = drawn.querySelector(".chat__table td:last-child") as HTMLElement;
		expect(state.style.textAlign).toBe("right");
		expect(state.querySelector(":scope > .chat__cell > del")?.textContent).toBe("done");
		expect(drawn.querySelector("hr.chat__rule")).not.toBeNull();
	});

	it("opens a web link outside the app on a tap or Enter, and leaves other addresses as words", () => {
		const root = document.createElement("div");
		root.append(row("agent", "[the spec](https://example.com/spec) or [mail](mailto:mina@example.com)"));
		const open = vi.fn();
		onMessageLinks(root, open);
		const link = root.querySelector<HTMLElement>("[data-message-link]");
		expect(link?.textContent).toBe("the spec");
		expect(root.querySelectorAll("[data-message-link]")).toHaveLength(1);
		link?.click();
		link?.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
		link?.dispatchEvent(new KeyboardEvent("keydown", { key: "a", bubbles: true }));
		expect(open.mock.calls).toEqual([["https://example.com/spec"], ["https://example.com/spec"]]);
	});

	// The desktop opens a Markdown link to a file (#2908); the phone opens no
	// file on its author's computer, so the link is the text it was written as.
	it("shows a Markdown link to a file as it was written, with nothing to tap", () => {
		const written = "Changed [the **parser**](src/lib/parser.ts#L12) and [README.md](README.md).";
		const drawn = row("agent", written);
		expect(drawn.querySelector(".chat__p")?.textContent).toBe(
			"Changed [the parser](src/lib/parser.ts#L12) and [README.md](README.md).",
		);
		expect(drawn.querySelector(".chat__p strong")?.textContent).toBe("parser");
		expect(drawn.querySelector("[data-message-link]")).toBeNull();
	});
});
